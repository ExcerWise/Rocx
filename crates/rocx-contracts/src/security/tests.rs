use std::path::Path;

use super::{
    ResourceLimits, TemplateTargetPolicy, classify_attached_template_target, sanitize_hyperlink_url,
};

#[test]
fn resource_limits_match_eight_budget_defaults() {
    let limits = ResourceLimits::default();
    assert_eq!(limits.max_part_bytes, 256 * 1024 * 1024);
    assert_eq!(limits.max_package_bytes, 512 * 1024 * 1024);
    assert_eq!(limits.max_package_entries, 10_000);
    assert_eq!(limits.inflate_ratio_floor_bytes, 64 * 1024);
    assert_eq!(limits.max_inflate_ratio, 100);
    assert_eq!(limits.max_memory_bytes, 512 * 1024 * 1024);
    assert_eq!(limits.max_text_chars, 50_000_000);
    assert_eq!(limits.max_xml_depth, 256);
    assert_eq!(limits.max_xml_nodes, 2_000_000);
    assert_eq!(limits.max_embedded_depth, 4);
    assert_eq!(limits.max_embedded_packages, 32);
    assert_eq!(limits.max_warnings, 1_000);
    assert_eq!(limits.max_markdown_elements, 200_000);
    assert_eq!(limits.max_markdown_list_items, 50_000);
    assert_eq!(limits.max_markdown_table_cells, 100_000);
    assert_eq!(limits.max_control_line_bytes, 1024 * 1024);

    let elevated = ResourceLimits::ELEVATED;
    assert_eq!(ResourceLimits::DEFAULT.max_xml_nodes, 2_000_000);
    assert_eq!(elevated.max_xml_nodes, 5_000_000);
    assert_eq!(
        elevated.max_package_bytes,
        ResourceLimits::DEFAULT.max_package_bytes
    );
}

#[test]
fn sanitizes_allowlisted_hyperlinks_and_rejects_hostile_uris() {
    assert_eq!(
        sanitize_hyperlink_url("https://example.com/a\tb\nc"),
        Some("https://example.com/abc".into())
    );
    assert_eq!(
        sanitize_hyperlink_url("  HTTPS://example.com/doc\r\n "),
        Some("https://example.com/doc".into())
    );
    assert_eq!(
        sanitize_hyperlink_url("mailto:user@example.com"),
        Some("mailto:user@example.com".into())
    );
    assert_eq!(
        sanitize_hyperlink_url("tel:+15550100"),
        Some("tel:+15550100".into())
    );
    assert_eq!(
        sanitize_hyperlink_url("ftp://files.example.com/a.docx"),
        Some("ftp://files.example.com/a.docx".into())
    );
    assert_eq!(sanitize_hyperlink_url("java\tscript:alert(1)"), None);
    assert_eq!(sanitize_hyperlink_url("vbscript:msgbox(1)"), None);
    assert_eq!(sanitize_hyperlink_url("file:///C:/Windows/win.ini"), None);
    assert_eq!(sanitize_hyperlink_url("data:text/html,<h1>x</h1>"), None);
    assert_eq!(sanitize_hyperlink_url("https://"), None);
    assert_eq!(sanitize_hyperlink_url("https:///evil"), None);
    assert_eq!(sanitize_hyperlink_url("https://example.com/\x00"), None);
}

#[test]
fn blocks_unc_and_remote_attached_template_targets() {
    let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
    assert_eq!(
        classify_attached_template_target(r"\\evil-smb\share\normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("//evil-smb/share/normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("file://evil-smb/share/normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("file:////evil-smb/share/normal.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("https://evil.example/a.dotx", trusted),
        TemplateTargetPolicy::BlockRemote
    );
    assert_eq!(
        classify_attached_template_target("ht\ttps://evil.example/a.dotx", trusted),
        TemplateTargetPolicy::BlockRemote
    );
}

#[test]
fn classifies_local_and_traversal_template_targets() {
    let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
    assert_eq!(
        classify_attached_template_target(
            r"C:\Users\demo\AppData\Roaming\Rocx\Templates\Memo.dotx",
            trusted
        ),
        TemplateTargetPolicy::AllowAutoUpdate
    );
    assert_eq!(
        classify_attached_template_target(
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/Memo.DOTX",
            trusted
        ),
        TemplateTargetPolicy::AllowAutoUpdate
    );
    assert_eq!(
        classify_attached_template_target(
            "file://localhost/C:/Users/demo/AppData/Roaming/Rocx/Templates/Sub/../Memo.dotx",
            trusted
        ),
        TemplateTargetPolicy::AllowAutoUpdate
    );
    assert_eq!(
        classify_attached_template_target(
            r"C:\Users\demo\AppData\Roaming\Rocx\Templates\..\escape.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(
            r"C:\Users\demo\AppData\Roaming\Rocx\Templates.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(r"C:\Users\demo\Desktop\Other.dotx", trusted),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(
            r"C:\Users\demo\AppData\Roaming\Rocx\Templates\NotTemplate.docx",
            trusted
        ),
        TemplateTargetPolicy::Invalid
    );
    assert_eq!(
        classify_attached_template_target("javascript:alert(1)", trusted),
        TemplateTargetPolicy::Invalid
    );
}

#[test]
fn classifies_posix_template_targets() {
    let posix_trusted = Path::new("/Users/demo/Library/Application Support/Rocx/Templates");
    assert_eq!(
        classify_attached_template_target(
            "file:///Users/demo/Library/Application Support/Rocx/Templates/Memo.dotx",
            posix_trusted
        ),
        TemplateTargetPolicy::AllowAutoUpdate
    );
    assert_eq!(
        classify_attached_template_target(
            "file://localhost/Users/demo/Library/Application Support/Rocx/Templates/../Other.dotx",
            posix_trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(
            "file:///Users/demo/Library/Application%20Support/Rocx/Templates/Memo.dotx",
            posix_trusted
        ),
        TemplateTargetPolicy::AllowAutoUpdate
    );
}

#[test]
fn blocks_mixed_separator_unc_template_targets() {
    let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
    for target in [
        r"/\evil-smb\share\normal.dotx",
        r"\/evil-smb\share\normal.dotx",
        r"file:///\\evil-smb\share\normal.dotx",
        r"file:///\evil-smb\share\normal.dotx",
        r"file://\\evil-smb/share/normal.dotx",
        r"file:/\evil-smb/share/normal.dotx",
        r"file:\/evil-smb/share/normal.dotx",
        r"file:\\evil-smb\share\normal.dotx",
        r"file://localhost/\evil-smb\share\normal.dotx",
    ] {
        assert_eq!(
            classify_attached_template_target(target, trusted),
            TemplateTargetPolicy::BlockUnc,
            "expected BlockUnc for {target}"
        );
    }
}

#[test]
fn handles_percent_encoded_file_uri_targets() {
    let trusted = Path::new(r"C:\Users\demo\AppData\Roaming\Rocx\Templates");
    assert_eq!(
        classify_attached_template_target(
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%2e%2e/escape.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%2e%2e%5cescape.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target(
            "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/..%2fescape.dotx",
            trusted
        ),
        TemplateTargetPolicy::PromptUserLocal
    );
    assert_eq!(
        classify_attached_template_target("file://%65vil-smb/share/a.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    assert_eq!(
        classify_attached_template_target("file:///%5c%5cevil-smb/share/a.dotx", trusted),
        TemplateTargetPolicy::BlockUnc
    );
    for invalid in [
        "file://localhost%2fevil/share/a.dotx",
        "file://evil%5csmb/share/a.dotx",
        "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%ZZ.dotx",
        "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/a%2.dotx",
        "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/a%00.dotx",
        "file:///C:/Users/demo/AppData/Roaming/Rocx/Templates/%ff.dotx",
    ] {
        assert_eq!(
            classify_attached_template_target(invalid, trusted),
            TemplateTargetPolicy::Invalid,
            "expected Invalid for {invalid}"
        );
    }
}

#[test]
fn secret_credential_redacts_debug_and_zeroizes_on_drop() {
    use super::SecretCredential;

    let mut cred = SecretCredential::new("S3cr3t-P@ssphrase!");
    assert_eq!(cred.as_str(), "S3cr3t-P@ssphrase!");
    assert!(!cred.is_empty());
    assert!(SecretCredential::new("").is_empty());

    let dbg = format!("{cred:?}");
    assert_eq!(dbg, "SecretCredential(<redacted>)");
    assert!(!dbg.contains("S3cr3t"));

    cred.zeroize_in_place();
    assert!(cred.bytes.iter().all(|&b| b == 0));
    assert!(cred.as_str().chars().all(|c| c == '\0'));
}

#[test]
fn community_security_providers_fail_closed() {
    use super::{
        CommunitySecurityProviders, OoxmlSigningRequest, ProtectionPasswordTuple, SecretCredential,
        SecurityProviders,
    };
    use crate::errors::EngineError;

    let providers = CommunitySecurityProviders::default();
    assert!(!providers.crypto().is_supported());
    assert!(!providers.password_verifier().is_supported());
    assert!(!providers.signature().is_supported());

    let dbg = format!("{providers:?}");
    assert!(dbg.contains("crypto_supported: false"));

    let cred = SecretCredential::new("pw");
    let limits = ResourceLimits::DEFAULT;
    let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
    assert!(providers.crypto().is_encrypted_container(&ole2));
    assert!(!providers.crypto().is_encrypted_container(b"PK\x03\x04"));
    assert_eq!(
        providers.crypto().decrypt_package(&ole2, &cred, &limits),
        Err(EngineError::EncryptedDocumentUnsupported)
    );
    assert_eq!(
        providers.crypto().encrypt_package(b"zip", &cred, &limits),
        Err(EngineError::EncryptedDocumentUnsupported)
    );

    let tuple = ProtectionPasswordTuple {
        algorithm_name: Some("SHA-512".to_owned()),
        hash_b64: Some("AAAA".to_owned()),
        ..ProtectionPasswordTuple::default()
    };
    assert!(!tuple.is_empty());
    assert!(ProtectionPasswordTuple::default().is_empty());
    assert_eq!(
        providers.password_verifier().verify_password(&tuple, &cred),
        Ok(false)
    );
    assert_eq!(
        providers.password_verifier().generate_password(&cred),
        Err(EngineError::EncryptedDocumentUnsupported)
    );

    assert_eq!(
        providers.signature().inspect_signatures(b"zip", &limits),
        Err(EngineError::DigitalSignatureUnsupported)
    );
    assert_eq!(
        providers.signature().verify_signatures(b"zip", &limits),
        Err(EngineError::DigitalSignatureUnsupported)
    );
    assert_eq!(
        providers.signature().sign_package(
            b"zip",
            &OoxmlSigningRequest::default(),
            Some(&cred),
            &limits,
        ),
        Err(EngineError::DigitalSignatureUnsupported)
    );
    assert_eq!(
        providers.signature().authorize_signature_line_sdt(),
        Err(EngineError::DigitalSignatureUnsupported)
    );
    assert!(!SecurityProviders::community().crypto().is_supported());
}
