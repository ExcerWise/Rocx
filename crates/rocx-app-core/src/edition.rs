#![forbid(unsafe_code)]

//! Open-core edition extension hooks allowing derivative editions to customize startup,
//! fonts, codecs, session policies, and optional UI actions without forking the core app.

use std::collections::BTreeMap;
use std::path::Path;

use rocx_commands::EditorSession;
use rocx_contracts::{EditionInfo, SecurityProviders};
use rocx_fonts::FontRegistry;
use rocx_io::FormatRegistry;
use rocx_sandbox::SandboxedDocumentLoader;

use crate::profile::ProfilePaths;

/// High-level grouping for optional edition-supplied Backstage or menu actions.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionActionCategory {
    /// Specialized document export or compliance conversion.
    Export = 0,
    /// Encryption, digital signatures, or credential verification.
    Security = 1,
    /// Enterprise policy, governance, or classification actions.
    Governance = 2,
}

/// Selectable choice item for [`EditionFieldKind::Select`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSelectOption {
    /// Internal option value stored in the submitted field map.
    pub value: String,
    /// User-facing option label displayed in the selector button.
    pub label: String,
}

/// Visual control variant for an [`EditionActionField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionFieldKind {
    /// Single-line text entry field.
    Text,
    /// Single-line secret/passphrase entry field.
    Secret,
    /// Boolean toggle checkbox (`"true"` / `"false"`).
    Checkbox,
    /// Fixed set of mutually exclusive choices.
    Select {
        /// Available options for this field.
        options: Vec<EditionSelectOption>,
    },
}

/// Single form field rendered in an edition-supplied action dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionField {
    /// Field key passed back in [`EditionActionContext::values`].
    pub id: String,
    /// Human-readable label displayed next to the control.
    pub label: String,
    /// Placeholder hint shown when a text field is empty.
    pub placeholder: String,
    /// Field widget kind.
    pub kind: EditionFieldKind,
    /// Initial value seeded when opening the dialog.
    pub default_value: String,
    /// Whether non-empty input is required before execution.
    pub required: bool,
}

/// Metadata describing an interactive edition-supplied desktop or tablet action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionDescriptor {
    /// Stable identifier passed to [`EditionHooks::execute_ui_action`].
    pub id: String,
    /// User-facing action title shown in Backstage and dialog header.
    pub label: String,
    /// Short explanatory summary shown inside the action dialog.
    pub description: String,
    /// Logical category used for rail ordering and iconography.
    pub category: EditionActionCategory,
    /// Primary submit button label (for example `"Export"` or `"Apply"`).
    pub submit_label: String,
    /// Parameter fields rendered inside the modal dialog.
    pub fields: Vec<EditionActionField>,
}

/// Compact indicator chip contributed to the status bar by [`EditionHooks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionStatusBadge {
    /// Stable element identifier suffix for UI rendering.
    pub id: String,
    /// Concise status bar label text.
    pub label: String,
    /// Hover tooltip text.
    pub tooltip: String,
    /// Optional [`EditionActionDescriptor::id`] opened when clicking the badge.
    pub action_id: Option<String>,
}

/// Mutable execution context passed to [`EditionHooks::execute_ui_action`].
pub struct EditionActionContext<'a> {
    /// Active editor session for the focused window.
    pub session: &'a mut EditorSession,
    /// Resolved application profile paths.
    pub profile: &'a ProfilePaths,
    /// Submitted field values keyed by [`EditionActionField::id`].
    pub values: &'a BTreeMap<String, String>,
}

/// Result returned by [`EditionHooks::execute_ui_action`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionOutcome {
    /// Concise summary message shown in the modal result box and status banner.
    pub status_message: String,
    /// Additional diagnostic or verification detail lines shown inside the modal dialog.
    pub details: Vec<String>,
    /// Optional updated `.docx`/`.dotx` package bytes to reload into the active session.
    pub updated_docx_bytes: Option<Vec<u8>>,
}

/// Optional activation prompt descriptor returned by [`EditionHooks::about_license_prompt`]
/// when the edition supports importing a license artifact from the About dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionLicensePrompt {
    /// Button label shown in the About dialog (for example `"I have a license..."`).
    pub button_label: String,
    /// Native file picker title (for example `"Select License File (.rocxlic)"`).
    pub file_dialog_title: String,
    /// Optional explanatory hint shown above the button (for example invalid or expired license).
    pub status_hint: Option<String>,
}

/// Extension hooks allowing derivative editions (such as `Rocx Pro`) to customize startup,
/// fonts, codecs, session policies, and optional UI actions without forking the core app.
pub trait EditionHooks: Send + Sync + 'static {
    /// Returns metadata describing this edition's identity and enabled capabilities.
    fn edition(&self) -> EditionInfo {
        EditionInfo::COMMUNITY
    }

    /// Returns optional edition-specific lines displayed below the version info in the About dialog
    /// (empty for default Community builds).
    fn about_info_lines(&self, _profile: &ProfilePaths) -> Vec<String> {
        Vec::new()
    }

    /// Returns an optional license import prompt displayed in the About dialog when no valid
    /// license is active (`None` for Community builds or already-licensed builds).
    fn about_license_prompt(&self, _profile: &ProfilePaths) -> Option<EditionLicensePrompt> {
        None
    }

    /// Validates and installs raw license file contents into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_bytes(&self, _profile: &ProfilePaths, _bytes: &[u8]) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Reads, validates, and copies a selected license file into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_file(
        &self,
        _profile: &ProfilePaths,
        _source_path: &Path,
    ) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Runs early startup validation or initialization against the resolved user profile.
    fn on_startup(&self, _profile: &ProfilePaths) -> Result<(), String> {
        Ok(())
    }

    /// Registers additional bundled or licensed font faces before startup document layout runs.
    fn register_fonts(&self, _registry: &mut FontRegistry) {}

    /// Registers additional document importers or exporters on the session's [`FormatRegistry`].
    fn configure_formats(&self, _registry: &mut FormatRegistry) {}

    /// Configures open-core [`SecurityProviders`] (encryption, protection password verification,
    /// and digital signatures). Default is a fail-closed Community no-op.
    fn configure_security_providers(&self, _providers: &mut SecurityProviders) {}

    /// Configures the [`SandboxedDocumentLoader`] used for out-of-process document imports.
    fn configure_sandbox_loader(&self, _loader: &mut SandboxedDocumentLoader) {}

    /// Applies edition-specific runtime policies or proofing extensions to the [`EditorSession`].
    fn configure_session(&self, _session: &mut EditorSession) {}

    /// Returns interactive UI actions exposed by this edition (empty for default builds).
    fn ui_actions(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionActionDescriptor> {
        Vec::new()
    }

    /// Returns compact status bar badges for the active document/session (empty for default builds).
    fn status_badges(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionStatusBadge> {
        Vec::new()
    }

    /// Executes an interactive action previously returned by [`Self::ui_actions`].
    fn execute_ui_action(
        &self,
        _action_id: &str,
        _ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        Err("edition action is not supported in this build".to_owned())
    }
}

/// Default no-op [`EditionHooks`] implementation used by the MIT Community edition.
#[derive(Debug, Default, Clone, Copy)]
pub struct CommunityHooks;

impl EditionHooks for CommunityHooks {}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_contracts::EditionInfo;
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_io::FormatRegistry;
    use rocx_sandbox::SandboxedDocumentLoader;

    use super::{
        CommunityHooks, EditionActionCategory, EditionActionContext, EditionActionDescriptor,
        EditionActionField, EditionActionOutcome, EditionFieldKind, EditionHooks,
        EditionLicensePrompt, EditionSelectOption, EditionStatusBadge,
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
        assert!(!formats.security_providers().password_verifier().is_supported());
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
}
