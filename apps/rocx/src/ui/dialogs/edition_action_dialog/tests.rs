use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{EditorSession, SessionConfig};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::FormatRegistry;

use super::{
    EDITION_ACTION_INPUT_KEYS, EditionActionDialogState, checkbox_is_true,
    execute_edition_action_state,
};
use crate::launcher::{
    CommunityHooks, EditionActionCategory, EditionActionContext, EditionActionDescriptor,
    EditionActionField, EditionActionOutcome, EditionFieldKind, EditionHooks, EditionSelectOption,
};
use crate::profile::{DesktopSettings, ProfilePaths};
use crate::state::DocumentWindowState;

struct FakeActionHooks {
    should_fail: bool,
}

impl EditionHooks for FakeActionHooks {
    fn library_action(
        &self,
        _: &EditorSession,
    ) -> Option<rocx_app_core::edition::EditionLibraryAction> {
        Some(rocx_app_core::edition::EditionLibraryAction {
            id: "test.library",
            label: "Library",
            details: "Details",
        })
    }

    fn execute_library_action(
        &self,
        _: EditionActionContext<'_>,
        selected: &[std::path::PathBuf],
        filter: &mut Option<std::collections::BTreeSet<std::path::PathBuf>>,
    ) -> Result<EditionActionOutcome, String> {
        *filter = Some(selected.iter().cloned().collect());
        Ok(EditionActionOutcome {
            status_message: "Filtered".into(),
            ..Default::default()
        })
    }

    fn ui_actions(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionActionDescriptor> {
        vec![sample_descriptor()]
    }

    fn execute_ui_action(
        &self,
        action_id: &str,
        ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        if self.should_fail {
            return Err("backend failed".to_owned());
        }
        let out = ctx.values.get("output").cloned().unwrap_or_default();
        let flag = ctx.values.get("flag").cloned().unwrap_or_default();
        Ok(EditionActionOutcome {
            status_message: format!("ran {action_id} -> {out}"),
            details: vec![format!("flag={flag}")],
            updated_docx_bytes: None,
        })
    }
}

fn sample_descriptor() -> EditionActionDescriptor {
    EditionActionDescriptor {
        id: "test.action".to_owned(),
        label: "Test Action".to_owned(),
        description: "Exercise generic form fields".to_owned(),
        category: EditionActionCategory::Export,
        submit_label: "Execute".to_owned(),
        fields: vec![
            EditionActionField {
                id: "output".to_owned(),
                label: "Output".to_owned(),
                placeholder: "C:/tmp/out.pdf".to_owned(),
                kind: EditionFieldKind::Text,
                default_value: String::new(),
                required: true,
            },
            EditionActionField {
                id: "secret".to_owned(),
                label: "Password".to_owned(),
                placeholder: "Passphrase".to_owned(),
                kind: EditionFieldKind::Secret,
                default_value: "pw".to_owned(),
                required: false,
            },
            EditionActionField {
                id: "flag".to_owned(),
                label: "Include".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Checkbox,
                default_value: "true".to_owned(),
                required: false,
            },
            EditionActionField {
                id: "mode".to_owned(),
                label: "Mode".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Select {
                    options: vec![
                        EditionSelectOption {
                            value: "a".to_owned(),
                            label: "Mode A".to_owned(),
                        },
                        EditionSelectOption {
                            value: "b".to_owned(),
                            label: "Mode B".to_owned(),
                        },
                    ],
                },
                default_value: "a".to_owned(),
                required: false,
            },
        ],
    }
}

#[test]
fn open_validate_text_slots_and_execute_roundtrip() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join(format!("rocx-ea-{nanos}")));
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let mut st = EditionActionDialogState::default();
    assert!(st.validate().is_err());

    st.open(sample_descriptor());
    assert_eq!(st.text_slot_bindings().len(), 2);
    assert_eq!(st.text_slot_bindings()[0].0, EDITION_ACTION_INPUT_KEYS[0]);
    assert_eq!(st.text_slot_bindings()[1].0, EDITION_ACTION_INPUT_KEYS[1]);
    assert!(checkbox_is_true(st.values.get("flag"), "false"));

    // Missing required output field triggers validation error.
    let err = st
        .execute(
            &FakeActionHooks { should_fail: false },
            &mut session,
            &profile,
            None,
        )
        .unwrap_err();
    assert!(err.contains("Output"));
    assert!(st.validation_error.is_some());

    // Populating slot 0 clears validation error and allows execution.
    st.set_text_slot(0, "/tmp/test.pdf".to_owned());
    st.set_value("flag", "false".to_owned());
    let outcome = st
        .execute(
            &FakeActionHooks { should_fail: false },
            &mut session,
            &profile,
            None,
        )
        .expect("action succeeds");
    assert_eq!(outcome.status_message, "ran test.action -> /tmp/test.pdf");
    assert_eq!(st.result_details, vec!["flag=false"]);
    assert!(st.validation_error.is_none());

    // Hook error clears stale result and surfaces error message.
    let hook_err = st
        .execute(
            &FakeActionHooks { should_fail: true },
            &mut session,
            &profile,
            None,
        )
        .unwrap_err();
    assert_eq!(hook_err, "backend failed");
    assert_eq!(st.validation_error.as_deref(), Some("backend failed"));
    assert!(st.result_message.is_none());
    assert!(st.result_details.is_empty());
}

#[test]
fn community_hooks_expose_no_actions_and_reject_execution() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ea-comm"));
    let hooks = CommunityHooks;
    assert!(hooks.ui_actions(&session, &profile).is_empty());
    assert!(hooks.status_badges(&session, &profile).is_empty());
    assert!(hooks.ui_actions(&session, &profile).is_empty());

    let values = BTreeMap::new();
    let err = hooks
        .execute_ui_action(
            "any.action",
            EditionActionContext {
                session: &mut session,
                profile: &profile,
                values: &values,
            },
        )
        .unwrap_err();
    assert!(err.contains("not supported"));

    let _ = FontRegistry::new(DiscoveryMode::BundledOnly);
    let _ = FormatRegistry::default();
}

#[test]
fn execute_edition_action_state_updates_window_status_banner() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ea-win"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
    .with_edition_hooks(Arc::new(FakeActionHooks { should_fail: false }));
    let mut dialog = EditionActionDialogState::default();
    dialog.open(sample_descriptor());
    dialog.set_text_slot(0, "ok.pdf".to_owned());
    let outcome = execute_edition_action_state(&mut state, &mut dialog).expect("run");
    assert_eq!(
        state.chrome.last_status_banner.as_deref(),
        Some(outcome.status_message.as_str())
    );
    let mut descriptor = sample_descriptor();
    descriptor.id = "test.library".into();
    dialog.open(descriptor);
    dialog.set_text_slot(0, "ok.pdf".to_owned());
    state.chrome.document_library.visible = true;
    state.chrome.document_library.selected_paths = vec!["a.docx".into(), "b.docx".into()];
    execute_edition_action_state(&mut state, &mut dialog).expect("library action");
    let library = &state.chrome.document_library;
    assert_eq!(
        library.edition_filter,
        Some(library.selected_paths.iter().cloned().collect())
    );
    assert_eq!(dialog.result_message.as_deref(), Some("Filtered"));
}
