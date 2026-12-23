use std::collections::BTreeMap;
use std::path::Path;

use rocx_commands::{EditorSession, SessionConfig};
use rocx_contracts::EditionInfo;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::FormatRegistry;
use rocx_sandbox::SandboxedDocumentLoader;

use super::{
    CommunityHooks, EditionActionCategory, EditionActionContext, EditionActionDescriptor,
    EditionActionField, EditionActionOutcome, EditionFieldKind, EditionHooks, EditionLicensePrompt,
    EditionSelectOption, EditionStatusBadge,
};
use crate::profile::ProfilePaths;

#[test]
fn community_hooks_defaults_are_safe_noops() {
    let hooks = CommunityHooks;
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-edition-test"));
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    assert_eq!(hooks.edition(), EditionInfo::COMMUNITY);
    assert!(hooks.about_info_lines(&profile).is_empty());
    assert!(hooks.about_license_prompt(&profile).is_none());
    assert!(hooks.install_license_bytes(&profile, b"test").is_err());
    assert!(
        hooks
            .install_license_file(&profile, Path::new("test.rocxlic"))
            .is_err()
    );
    assert!(hooks.on_startup(&profile).is_ok());
    assert!(hooks.ui_actions(&session, &profile).is_empty());
    assert!(hooks.status_badges(&session, &profile).is_empty());

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    hooks.register_fonts(&mut fonts);
    let mut formats = FormatRegistry::with_builtin_codecs();
    hooks.configure_formats(&mut formats);
    hooks.configure_security_providers(formats.security_providers_mut());
    assert!(!formats.security_providers().crypto().is_supported());
    assert!(
        !formats
            .security_providers()
            .password_verifier()
            .is_supported()
    );
    assert!(!formats.security_providers().signature().is_supported());
    let mut loader = SandboxedDocumentLoader::new();
    hooks.configure_sandbox_loader(&mut loader);
    hooks.configure_session(&mut session);

    let values = BTreeMap::new();
    let err = hooks
        .execute_ui_action(
            "unknown",
            EditionActionContext {
                session: &mut session,
                profile: &profile,
                values: &values,
            },
        )
        .expect_err("community hooks reject ui action");
    assert!(err.contains("not supported"));
}

#[test]
fn edition_descriptor_types_construct_and_compare() {
    let desc = EditionActionDescriptor {
        id: "export.pdfa".to_owned(),
        label: "PDF/A".to_owned(),
        description: "Archival export".to_owned(),
        category: EditionActionCategory::Export,
        submit_label: "Export".to_owned(),
        fields: vec![EditionActionField {
            id: "level".to_owned(),
            label: "Level".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::Select {
                options: vec![EditionSelectOption {
                    value: "2b".to_owned(),
                    label: "PDF/A-2b".to_owned(),
                }],
            },
            default_value: "2b".to_owned(),
            required: true,
        }],
    };
    assert_eq!(desc.category, EditionActionCategory::Export);
    let badge = EditionStatusBadge {
        id: "policy".to_owned(),
        label: "Internal".to_owned(),
        tooltip: "Classification".to_owned(),
        action_id: Some(desc.id.clone()),
    };
    assert_eq!(badge.action_id.as_deref(), Some("export.pdfa"));
    let outcome = EditionActionOutcome::default();
    assert!(outcome.status_message.is_empty());
    assert!(outcome.details.is_empty());
    assert!(outcome.updated_docx_bytes.is_none());
    let prompt = EditionLicensePrompt {
        button_label: "Import".to_owned(),
        file_dialog_title: "Select".to_owned(),
        status_hint: None,
    };
    assert_eq!(prompt.button_label, "Import");
}

#[test]
fn custom_edition_hooks_configure_security_providers_on_registry_and_session() {
    use std::sync::Arc;

    use rocx_contracts::{
        EngineError, OoxmlCryptoProvider, ResourceLimits, SecretCredential, SecurityProviders,
    };

    struct MockProCrypto;
    impl OoxmlCryptoProvider for MockProCrypto {
        fn is_encrypted_container(&self, _bytes: &[u8]) -> bool {
            false
        }

        fn decrypt_package(
            &self,
            bytes: &[u8],
            _credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(bytes.to_vec())
        }

        fn encrypt_package(
            &self,
            package_bytes: &[u8],
            _credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(package_bytes.to_vec())
        }
    }

    struct MockProHooks;
    impl EditionHooks for MockProHooks {
        fn configure_security_providers(&self, providers: &mut SecurityProviders) {
            providers.crypto = Arc::new(MockProCrypto);
        }
    }

    let hooks = MockProHooks;
    let mut registry = FormatRegistry::with_builtin_codecs();
    hooks.configure_security_providers(registry.security_providers_mut());
    assert!(registry.security_providers().crypto().is_supported());
    assert!(!registry.security_providers().signature().is_supported());

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(!session.security_providers().crypto().is_supported());
    hooks.configure_security_providers(session.security_providers_mut());
    assert!(session.security_providers().crypto().is_supported());
}

#[test]
fn action_chrome_lookup_and_toolbar_filtering() {
    use super::{EditionActionChrome, EditionActionCommand, EditionActionMenu};

    let hooks = CommunityHooks;
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(hooks.action_chrome(&session, "any").is_none());

    let chrome = EditionActionChrome {
        operation_field_id: "operation".to_owned(),
        date_fields: vec!["due".to_owned()],
        field_visibility_rules: Vec::new(),
        regex_help_triggers: Vec::new(),
        menus: vec![EditionActionMenu {
            id: "main".to_owned(),
            label: "Organize".to_owned(),
            items: vec![
                EditionActionCommand {
                    value: "list".to_owned(),
                    label: "Overview".to_owned(),
                    toolbar_label: Some("Overview".to_owned()),
                    icon: "list".to_owned(),
                    separator_before: false,
                    run_immediately: true,
                    visible_fields: Vec::new(),
                    submit_label: Some("Refresh".to_owned()),
                },
                EditionActionCommand {
                    value: "save".to_owned(),
                    label: "Save".to_owned(),
                    toolbar_label: None,
                    icon: "save".to_owned(),
                    separator_before: true,
                    run_immediately: false,
                    visible_fields: vec!["collection".to_owned()],
                    submit_label: None,
                },
            ],
        }],
    };
    assert_eq!(
        chrome.find_command("save").map(|c| c.label.as_str()),
        Some("Save")
    );
    assert!(chrome.find_command("missing").is_none());
    let tb = chrome.toolbar_commands();
    assert_eq!(tb.len(), 1);
    assert_eq!(tb[0].value, "list");
    assert!(chrome.is_date_field("due"));
    assert!(!chrome.is_date_field("owner"));
}

#[test]
fn execute_ui_action_result_defaults_to_empty_items_and_no_auto_run() {
    let hooks = CommunityHooks;
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ed-res-test"));
    assert!(!hooks.auto_run_ui_action(&session, "any"));
    let err = hooks
        .execute_ui_action_result(
            "any",
            EditionActionContext {
                session: &mut session,
                profile: &profile,
                values: &BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert!(err.contains("not supported"));
}

#[test]
fn chrome_field_visibility_rules_and_regex_help_triggers() {
    use super::{
        EditionActionChrome, EditionActionDescriptor, EditionActionField, EditionFieldRegexHelp,
        EditionFieldVisibilityRule,
    };

    let descriptor = EditionActionDescriptor {
        id: "test.rules".to_owned(),
        label: "Rules".to_owned(),
        description: String::new(),
        category: EditionActionCategory::Governance,
        submit_label: "Run".to_owned(),
        fields: vec![
            EditionActionField {
                id: "mode".to_owned(),
                label: "Mode".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Select {
                    options: Vec::new(),
                },
                default_value: "plain".to_owned(),
                required: false,
            },
            EditionActionField {
                id: "scope".to_owned(),
                label: "Scope".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Text,
                default_value: "all".to_owned(),
                required: false,
            },
            EditionActionField {
                id: "query".to_owned(),
                label: "Query".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Text,
                default_value: String::new(),
                required: true,
            },
        ],
    };
    let chrome = EditionActionChrome {
        operation_field_id: "op".to_owned(),
        date_fields: Vec::new(),
        menus: Vec::new(),
        field_visibility_rules: vec![
            EditionFieldVisibilityRule {
                field_id: "query".to_owned(),
                depends_on_field: "mode".to_owned(),
                allowed_values: vec!["plain".to_owned(), "regex".to_owned()],
            },
            EditionFieldVisibilityRule {
                field_id: "query".to_owned(),
                depends_on_field: "scope".to_owned(),
                allowed_values: vec!["all".to_owned()],
            },
        ],
        regex_help_triggers: vec![EditionFieldRegexHelp {
            field_id: "query".to_owned(),
            depends_on_field: "mode".to_owned(),
            equals_value: "regex".to_owned(),
        }],
    };

    // Uses field default_value fallback when values map is empty.
    let empty = BTreeMap::new();
    assert!(chrome.is_field_visible_for_rules(&descriptor, &empty, "query"));
    assert!(chrome.is_field_visible_for_rules(&descriptor, &empty, "uncontrolled"));
    assert!(!chrome.shows_regex_help(&descriptor, &empty, "query"));

    // Multi-rule AND semantics: failing one rule hides the field.
    let mut vals = BTreeMap::from([("mode".to_owned(), "regex".to_owned())]);
    assert!(chrome.is_field_visible_for_rules(&descriptor, &vals, "query"));
    assert!(chrome.shows_regex_help(&descriptor, &vals, "query"));
    assert!(!chrome.shows_regex_help(&descriptor, &vals, "scope"));

    vals.insert("scope".to_owned(), "none".to_owned());
    assert!(!chrome.is_field_visible_for_rules(&descriptor, &vals, "query"));

    vals.insert("scope".to_owned(), "all".to_owned());
    vals.insert("mode".to_owned(), "preset".to_owned());
    assert!(!chrome.is_field_visible_for_rules(&descriptor, &vals, "query"));
    assert!(!chrome.shows_regex_help(&descriptor, &vals, "query"));
}
