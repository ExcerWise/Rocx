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
    let parsed = parse_action_values_json(r#"{"name":"Alice","flag":true,"count":3,"skip":null}"#)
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
    let session = rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
        .expect("blank");
    assert!(hooks.about_info_lines(&profile).is_empty());
    assert!(hooks.about_license_prompt(&profile).is_none());
    assert!(hooks.ui_actions(&session, &profile).is_empty());
    assert!(hooks.status_badges(&session, &profile).is_empty());
}

#[cfg(feature = "pro")]
#[test]
fn pro_android_rejects_unsigned_license_and_restarts_in_fallback() {
    let path = std::env::temp_dir().join(format!("rocx-android-license-{}", std::process::id()));
    let profile = rocx_app_core::profile::ProfilePaths::from_root(path.clone());
    let hooks = build_edition_hooks();
    hooks.on_startup(&profile).unwrap();
    assert!(hooks.about_license_prompt(&profile).is_some());
    let fake = br#"{"edition":"pro","licensee":"test","key":"ROCX-PRO-12345678"}"#;
    assert!(hooks.install_license_bytes(&profile, fake).is_err());
    let restarted = build_edition_hooks();
    restarted.on_startup(&profile).unwrap();
    assert!(restarted.about_license_prompt(&profile).is_some());
    let _ = std::fs::remove_dir_all(path);
}

#[cfg(feature = "pro")]
mod legacy_provider_fixture_tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_app_core::edition::EditionActionContext;
    use rocx_app_core::profile::ProfilePaths;
    use rocx_commands::{AuditEvent, AuditSink, EditorSession, SessionConfig, SessionPolicy};
    use rocx_store::read_document_protection;

    fn build_edition_hooks() -> Arc<dyn rocx_app_core::edition::EditionHooks> {
        Arc::new(super::super::pro_impl::AndroidProHooks)
    }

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
