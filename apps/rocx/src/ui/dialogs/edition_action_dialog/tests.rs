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
            spawn_workspace_path: None,
            ..Default::default()
        })
    }
}

pub(super) fn sample_descriptor() -> EditionActionDescriptor {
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
fn long_questionnaire_maps_every_input_and_clears_previous_answers() {
    let mut form = sample_descriptor();
    let field = form.fields[0].clone();
    form.fields = (0..16)
        .map(|index| EditionActionField {
            id: format!("input-{index}"),
            ..field.clone()
        })
        .collect();
    let mut dialog = EditionActionDialogState::default();
    dialog.open(form);
    for index in 0..16 {
        dialog.set_text_slot(index, format!("value-{index}"));
    }
    let bindings = dialog.text_slot_bindings();
    assert_eq!(bindings.len(), 16);
    for (index, (key, id, value, _)) in bindings.into_iter().enumerate() {
        assert_eq!(key, format!("edition.field.{index}"));
        assert_eq!(id, format!("input-{index}"));
        assert_eq!(value, format!("value-{index}"));
    }
    dialog.open(sample_descriptor());
    assert!(!dialog.values.contains_key("input-15"));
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

#[test]
fn chrome_field_visibility_and_icon_mapping() {
    use super::{action_chrome_icon, active_operation_value, should_render_field};
    use crate::launcher::{EditionActionChrome, EditionActionCommand, EditionActionMenu};

    let chrome = EditionActionChrome {
        operation_field_id: "mode".to_owned(),
        date_fields: vec!["due".to_owned()],
        field_visibility_rules: Vec::new(),
        regex_help_triggers: Vec::new(),
        menus: vec![EditionActionMenu {
            id: "org".to_owned(),
            label: "Organize".to_owned(),
            items: vec![
                EditionActionCommand {
                    value: "a".to_owned(),
                    label: "Mode A".to_owned(),
                    toolbar_label: Some("A".to_owned()),
                    icon: "search".to_owned(),
                    separator_before: false,
                    run_immediately: false,
                    visible_fields: vec!["output".to_owned()],
                    submit_label: Some("Run A".to_owned()),
                },
                EditionActionCommand {
                    value: "b".to_owned(),
                    label: "Mode B".to_owned(),
                    toolbar_label: None,
                    icon: "unknown".to_owned(),
                    separator_before: true,
                    run_immediately: true,
                    visible_fields: Vec::new(),
                    submit_label: None,
                },
            ],
        }],
    };
    let mut dialog = EditionActionDialogState::default();
    dialog.open(sample_descriptor());
    assert_eq!(active_operation_value(&chrome, &dialog), "a");
    let cmd_a = chrome.find_command("a").unwrap();
    assert!(!should_render_field("mode", Some(&chrome), Some(cmd_a)));
    assert!(should_render_field("output", Some(&chrome), Some(cmd_a)));
    assert!(!should_render_field("secret", Some(&chrome), Some(cmd_a)));
    assert!(should_render_field("secret", None, None));

    dialog.set_value("mode", "b".to_owned());
    assert_eq!(active_operation_value(&chrome, &dialog), "b");
    let cmd_b = chrome.find_command("b").unwrap();
    assert!(!should_render_field("output", Some(&chrome), Some(cmd_b)));
    // Text slot indices remain stable across visibility filtering.
    assert_eq!(dialog.text_slot_bindings()[1].1, "secret");

    assert_eq!(
        action_chrome_icon("search"),
        gpui_kit::assets::IconName::Search
    );
    assert_eq!(
        action_chrome_icon("rename"),
        gpui_kit::assets::IconName::Pencil
    );
    assert_eq!(
        action_chrome_icon("nonexistent"),
        gpui_kit::assets::IconName::CircleDot
    );
    assert!(chrome.is_date_field("due"));
    assert!(!chrome.is_date_field("output"));
}

#[test]
fn refresh_descriptor_updates_select_options_and_resets_removed_value() {
    let mut dialog = EditionActionDialogState::default();
    dialog.open(sample_descriptor());
    dialog.set_value("mode", "b".to_owned());
    dialog.set_value("output", "keep.pdf".to_owned());
    dialog.result_message = Some("Done".to_owned());

    let mut refreshed = sample_descriptor();
    let mode_field = refreshed
        .fields
        .iter_mut()
        .find(|f| f.id == "mode")
        .unwrap();
    mode_field.kind = EditionFieldKind::Select {
        options: vec![EditionSelectOption {
            value: "a".to_owned(),
            label: "Mode A".to_owned(),
        }],
    };
    dialog.refresh_descriptor(refreshed);
    assert_eq!(dialog.values.get("mode").map(String::as_str), Some("a"));
    assert_eq!(
        dialog.values.get("output").map(String::as_str),
        Some("keep.pdf")
    );
    assert_eq!(dialog.result_message.as_deref(), Some("Done"));
}

#[test]
fn result_items_support_selection_category_filtering_and_row_actions() {
    use crate::launcher::{EditionActionResult, EditionActionResultItem, EditionResultAction};

    struct RichHooks {
        fail_row: bool,
    }
    impl EditionHooks for RichHooks {
        fn ui_actions(
            &self,
            _session: &EditorSession,
            _profile: &ProfilePaths,
        ) -> Vec<EditionActionDescriptor> {
            vec![sample_descriptor()]
        }
        fn execute_ui_action_result(
            &self,
            _action_id: &str,
            ctx: EditionActionContext<'_>,
        ) -> Result<EditionActionResult, String> {
            if self.fail_row && ctx.values.get("op").map(String::as_str) == Some("jump") {
                return Err("outdated finding".to_owned());
            }
            let op = ctx.values.get("op").cloned().unwrap_or_default();
            let items = vec![
                EditionActionResultItem {
                    id: "0-1".to_owned(),
                    badge: "WARNING".to_owned(),
                    tone: "warning".to_owned(),
                    title: "style.heading-level".to_owned(),
                    location: "word/document.xml · ¶1".to_owned(),
                    message: "Skipped heading".to_owned(),
                    evidence: Some("Intro".to_owned()),
                    category: Some("style".to_owned()),
                    category_label: Some("Styles".to_owned()),
                    actions: vec![EditionResultAction {
                        fill_form: false,
                        save_as: None,
                        copy_text: None,
                        label: "Jump to".to_owned(),
                        values: BTreeMap::from([("op".to_owned(), "jump".to_owned())]),
                        primary: false,
                        reveal_selection: true,
                        jump_to_page: None,
                    }],
                },
                EditionActionResultItem {
                    id: "0-2".to_owned(),
                    badge: "INFO".to_owned(),
                    tone: "info".to_owned(),
                    title: "privacy.metadata".to_owned(),
                    location: "Document".to_owned(),
                    message: "Review metadata".to_owned(),
                    evidence: None,
                    category: Some("privacy".to_owned()),
                    category_label: Some("Privacy".to_owned()),
                    actions: Vec::new(),
                },
            ];
            Ok(EditionActionResult {
                outcome: EditionActionOutcome {
                    status_message: format!("ok:{op}"),
                    details: Vec::new(),
                    updated_docx_bytes: None,
                    spawn_workspace_path: None,
                    ..Default::default()
                },
                items,
                highlights: Vec::new(),
                open_host_target: None,
            })
        }
    }

    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ea-rich"));
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut dialog = EditionActionDialogState::default();
    let mut desc = sample_descriptor();
    desc.fields.clear();
    dialog.open(desc);
    dialog
        .execute(&RichHooks { fail_row: false }, &mut session, &profile, None)
        .unwrap();
    assert_eq!(dialog.result_items.len(), 2);
    assert_eq!(
        dialog.result_category_summaries(),
        vec![
            ("style".to_owned(), "Styles".to_owned(), 1),
            ("privacy".to_owned(), "Privacy".to_owned(), 1),
        ]
    );
    dialog.toggle_result_category("style");
    assert_eq!(dialog.visible_result_items().len(), 1);
    dialog.toggle_result_category("style");
    assert_eq!(dialog.visible_result_items().len(), 2);
    dialog.select_result_item("missing");
    assert!(dialog.selected_result_id.is_none());
    dialog.select_result_item("0-1");
    assert_eq!(dialog.selected_result_id.as_deref(), Some("0-1"));

    // Row action merges overrides without mutating base dialog values.
    let overrides = BTreeMap::from([("op".to_owned(), "jump".to_owned())]);
    let out = dialog
        .execute_result_action(
            "0-2",
            &overrides,
            &RichHooks { fail_row: false },
            &mut session,
            &profile,
        )
        .unwrap();
    assert_eq!(out.outcome.status_message, "ok:jump");
    assert_eq!(dialog.selected_result_id.as_deref(), Some("0-2"));
    assert!(!dialog.values.contains_key("op"));

    // Row action error keeps existing list visible so user can inspect again or pick another item.
    assert!(
        dialog
            .execute_result_action(
                "0-1",
                &overrides,
                &RichHooks { fail_row: true },
                &mut session,
                &profile
            )
            .is_err()
    );
    assert_eq!(dialog.validation_error.as_deref(), Some("outdated finding"));
    assert_eq!(dialog.result_items.len(), 2);

    // Primary execution error clears stale rows.
    dialog.clear_results_on_error("blocked".to_owned());
    assert!(dialog.result_items.is_empty());
    assert!(dialog.selected_result_id.is_none());
}

#[test]
fn file_and_directory_path_fields_bind_text_slots_and_window_title_hint() {
    struct HintHooks;
    impl EditionHooks for HintHooks {
        fn window_title_hint(&self, _session: &EditorSession) -> Option<String> {
            Some("Smart Assembly".to_owned())
        }
    }

    let mut desc = sample_descriptor();
    desc.fields = vec![
        EditionActionField {
            id: "tpl".to_owned(),
            label: "Template".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::FilePath {
                filters: vec![("Word Document".to_owned(), vec!["docx".to_owned()])],
                save_mode: false,
                default_filename: None,
            },
            default_value: String::new(),
            required: true,
        },
        EditionActionField {
            id: "out_dir".to_owned(),
            label: "Output Folder".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::DirectoryPath,
            default_value: String::new(),
            required: false,
        },
    ];
    let mut dialog = EditionActionDialogState::default();
    dialog.open(desc);
    assert_eq!(dialog.text_slot_bindings().len(), 2);
    dialog.set_text_slot(0, "C:/docs/a.docx".to_owned());
    dialog.set_text_slot(1, "C:/out/result.docx".to_owned());
    assert_eq!(
        dialog.values.get("tpl").map(String::as_str),
        Some("C:/docs/a.docx")
    );
    assert_eq!(
        dialog.values.get("out_dir").map(String::as_str),
        Some("C:/out/result.docx")
    );

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ea-hint"));
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    )
    .with_edition_hooks(Arc::new(HintHooks));
    assert!(state.window_title().contains("[Smart Assembly]"));
}

#[test]
fn radio_field_controls_visibility_validation_and_keeps_text_slots_stable() {
    use super::is_field_visible_for_radios;
    use crate::launcher::EditionRadioOption;

    let mut desc = sample_descriptor();
    desc.fields = vec![
        EditionActionField {
            id: "source_kind".to_owned(),
            label: "Source".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::Radio {
                options: vec![
                    EditionRadioOption {
                        value: "file".to_owned(),
                        label: "File".to_owned(),
                        visible_fields: vec!["data_file".to_owned()],
                    },
                    EditionRadioOption {
                        value: "odbc".to_owned(),
                        label: "Data Connection".to_owned(),
                        visible_fields: vec!["odbc_conn".to_owned(), "odbc_query".to_owned()],
                    },
                ],
            },
            default_value: "file".to_owned(),
            required: true,
        },
        EditionActionField {
            id: "data_file".to_owned(),
            label: "Datasource file".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::FilePath {
                filters: Vec::new(),
                save_mode: false,
                default_filename: None,
            },
            default_value: String::new(),
            required: true,
        },
        EditionActionField {
            id: "odbc_conn".to_owned(),
            label: "ODBC connection string".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::TextWithAction {
                action_label: "Test connection".to_owned(),
                callback_cmd_id: "test_odbc".to_owned(),
            },
            default_value: String::new(),
            required: true,
        },
        EditionActionField {
            id: "odbc_query".to_owned(),
            label: "Query".to_owned(),
            placeholder: String::new(),
            kind: EditionFieldKind::Text,
            default_value: String::new(),
            required: true,
        },
    ];
    let mut dialog = EditionActionDialogState::default();
    dialog.open(desc);
    let action = dialog.action.as_ref().unwrap();
    assert!(is_field_visible_for_radios(
        action,
        &dialog.values,
        "data_file"
    ));
    assert!(!is_field_visible_for_radios(
        action,
        &dialog.values,
        "odbc_conn"
    ));
    assert!(!is_field_visible_for_radios(
        action,
        &dialog.values,
        "odbc_query"
    ));
    assert_eq!(dialog.text_slot_bindings().len(), 3);
    assert_eq!(dialog.text_slot_bindings()[1].1, "odbc_conn");

    // In "file" mode, empty hidden ODBC required fields do not fail validation.
    dialog.set_value("data_file", "C:/data.json".to_owned());
    assert!(dialog.validate().is_ok());

    // Switching to "odbc" flips visibility and skips hidden `data_file` requirement.
    dialog.set_value("source_kind", "odbc".to_owned());
    dialog.set_value("data_file", String::new());
    let action = dialog.action.as_ref().unwrap();
    assert!(!is_field_visible_for_radios(
        action,
        &dialog.values,
        "data_file"
    ));
    assert!(is_field_visible_for_radios(
        action,
        &dialog.values,
        "odbc_conn"
    ));
    assert!(dialog.validate().is_err());
    dialog.set_value("odbc_conn", "DSN=quotes".to_owned());
    dialog.set_value("odbc_query", "SELECT a FROM t".to_owned());
    assert!(dialog.validate().is_ok());
}

#[test]
fn highlight_range_roundtrips_millipoints_and_propagates_through_result_action() {
    use crate::launcher::{
        EditionActionResult, EditionHighlightRange, EditionHostDialog, EditionHostTarget,
    };

    let milli = EditionHighlightRange::rect_to_milli_pt([12.3456, 72.0, 200.5, 100.25]);
    assert_eq!(milli, [12_346, 72_000, 200_500, 100_250]);
    let hl = EditionHighlightRange {
        page_index: Some(0),
        rect_milli_pt: Some(milli),
        tone: "warning".to_owned(),
        tooltip: "Check margins".to_owned(),
        primary: true,
        ..EditionHighlightRange::default()
    };
    assert_eq!(hl.rect_pt(), Some([12.346, 72.0, 200.5, 100.25]));

    let nan_milli = EditionHighlightRange::rect_to_milli_pt([f64::NAN, f64::INFINITY, -1.0, 2.0]);
    assert_eq!(nan_milli, [0, 0, -1_000, 2_000]);

    struct HighlightHooks;
    impl EditionHooks for HighlightHooks {
        fn ui_actions(&self, _: &EditorSession, _: &ProfilePaths) -> Vec<EditionActionDescriptor> {
            vec![sample_descriptor()]
        }

        fn execute_ui_action_result(
            &self,
            _: &str,
            _: EditionActionContext<'_>,
        ) -> Result<EditionActionResult, String> {
            Ok(EditionActionResult {
                outcome: EditionActionOutcome {
                    status_message: "jumped".to_owned(),
                    ..Default::default()
                },
                items: Vec::new(),
                highlights: vec![EditionHighlightRange {
                    page_index: Some(0),
                    rect_milli_pt: Some(EditionHighlightRange::rect_to_milli_pt([
                        10.0, 20.0, 100.0, 40.0,
                    ])),
                    tone: "warning".to_owned(),
                    tooltip: "Highlight tip".to_owned(),
                    primary: true,
                    ..EditionHighlightRange::default()
                }],
                open_host_target: Some(EditionHostTarget::Dialog(EditionHostDialog::PageSetup)),
            })
        }
    }

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ea-hl"));
    let mut dialog = EditionActionDialogState::default();
    dialog.open(sample_descriptor());
    let res = dialog
        .execute_result_action(
            "item-1",
            &BTreeMap::new(),
            &HighlightHooks,
            &mut session,
            &profile,
        )
        .expect("result action ok");
    assert_eq!(res.highlights.len(), 1);
    assert_eq!(
        res.open_host_target,
        Some(EditionHostTarget::Dialog(EditionHostDialog::PageSetup))
    );

    let layout = session.ensure_layout().expect("layout").clone();
    let resolved = crate::ui::ruler::resolve_inspector_highlights(&layout, &res.highlights);
    assert_eq!(resolved.len(), 1);
    assert!(resolved[0].primary);
    assert_eq!(resolved[0].tooltip, "Highlight tip");

    let empty_para_hl = EditionHighlightRange {
        part_id: Some(session.package().main_part_id().as_str().to_owned()),
        paragraph_id: Some(session.selection().focus().paragraph_id.0),
        start_utf16: 0,
        end_utf16: 0,
        tone: "error".to_owned(),
        tooltip: "Empty heading".to_owned(),
        primary: true,
        ..EditionHighlightRange::default()
    };
    let resolved_para = crate::ui::ruler::resolve_inspector_highlights(&layout, &[empty_para_hl]);
    assert_eq!(resolved_para.len(), 1);
    assert!(resolved_para[0].rects_pt[0].width() >= 28.0);
    assert!(resolved_para[0].rects_pt[0].height() >= 14.0);
}

#[test]
fn visibility_rules_validation_regex_help_and_file_or_dir_slot() {
    use super::is_field_visible_in_dialog;
    use crate::launcher::{
        EditionActionChrome, EditionActionField, EditionFieldRegexHelp, EditionFieldVisibilityRule,
    };

    let descriptor = EditionActionDescriptor {
        id: "test.dynamic".to_owned(),
        label: "Dynamic".to_owned(),
        description: String::new(),
        category: EditionActionCategory::Governance,
        submit_label: "Run".to_owned(),
        fields: vec![
            EditionActionField {
                id: "target".to_owned(),
                label: "Target".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::FileOrDirectoryPath {
                    filters: vec![("Docs".to_owned(), vec!["docx".to_owned()])],
                },
                default_value: String::new(),
                required: false,
            },
            EditionActionField {
                id: "mode".to_owned(),
                label: "Mode".to_owned(),
                placeholder: String::new(),
                kind: EditionFieldKind::Select {
                    options: vec![
                        EditionSelectOption {
                            value: "plain".to_owned(),
                            label: "Plain".to_owned(),
                        },
                        EditionSelectOption {
                            value: "preset".to_owned(),
                            label: "Preset".to_owned(),
                        },
                        EditionSelectOption {
                            value: "regex".to_owned(),
                            label: "Regex".to_owned(),
                        },
                    ],
                },
                default_value: "plain".to_owned(),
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
        field_visibility_rules: vec![EditionFieldVisibilityRule {
            field_id: "query".to_owned(),
            depends_on_field: "mode".to_owned(),
            allowed_values: vec!["plain".to_owned(), "regex".to_owned()],
        }],
        regex_help_triggers: vec![EditionFieldRegexHelp {
            field_id: "query".to_owned(),
            depends_on_field: "mode".to_owned(),
            equals_value: "regex".to_owned(),
        }],
    };

    let mut dialog = EditionActionDialogState::default();
    dialog.open(descriptor.clone());
    // FileOrDirectoryPath participates in text slots before Text field.
    let slots = dialog.text_slot_bindings();
    assert_eq!(slots[0].1, "target");
    assert_eq!(slots[1].1, "query");

    // In plain mode, required query is visible -> validate_with_chrome rejects empty value.
    assert!(is_field_visible_in_dialog(
        &descriptor,
        &dialog.values,
        "query",
        Some(&chrome),
        None
    ));
    assert!(!chrome.shows_regex_help(&descriptor, &dialog.values, "query"));
    assert!(dialog.validate_with_chrome(Some(&chrome)).is_err());

    // In preset mode, query is hidden -> validate_with_chrome passes.
    dialog.set_value("mode", "preset".to_owned());
    assert!(!is_field_visible_in_dialog(
        &descriptor,
        &dialog.values,
        "query",
        Some(&chrome),
        None
    ));
    assert!(dialog.validate_with_chrome(Some(&chrome)).is_ok());

    // In regex mode, query is visible and regex help trigger activates.
    dialog.set_value("mode", "regex".to_owned());
    assert!(is_field_visible_in_dialog(
        &descriptor,
        &dialog.values,
        "query",
        Some(&chrome),
        None
    ));
    assert!(chrome.shows_regex_help(&descriptor, &dialog.values, "query"));
    assert!(dialog.validate_with_chrome(Some(&chrome)).is_err());
}

#[test]
fn history_restores_safe_inputs_but_never_secrets_destinations_or_stale_options() {
    let mut descriptor = sample_descriptor();
    for (id, save_mode) in [("read", false), ("save", true)] {
        descriptor.fields.push(EditionActionField {
            id: id.into(),
            label: id.into(),
            placeholder: String::new(),
            kind: EditionFieldKind::FilePath {
                filters: Vec::new(),
                save_mode,
                default_filename: None,
            },
            default_value: String::new(),
            required: false,
        });
    }
    let mut state = EditionActionDialogState::default();
    state.open(descriptor.clone());
    let history = BTreeMap::from([
        ("secret".into(), vec!["other".into()]),
        ("mode".into(), vec!["removed".into()]),
        ("output".into(), vec!["suggestion".into()]),
        ("read".into(), vec!["source".into()]),
        ("save".into(), vec!["destination".into()]),
    ]);
    state.update_history(history.clone(), true);
    assert_eq!(state.values["secret"], "pw");
    assert_eq!(state.values["mode"], descriptor.fields[3].default_value);
    assert_eq!(state.values["output"], "");
    assert_eq!(state.values["save"], "");
    assert_eq!(state.values["read"], "source");
    assert_eq!(state.history.len(), 2);
    assert_eq!(state.history["output"], ["suggestion"]);
    state.result_message = Some("old source".into());
    state.result_details.push("old result".into());
    state.set_value("read", "edited".into());
    assert!(state.result_details.is_empty());
    assert!(state.result_message.is_none());
    state.update_history(history, false);
    assert_eq!(state.values["read"], "edited");
    state.open(descriptor);
    assert!(state.history.is_empty());
    assert_eq!(state.values["read"], "");
}

#[test]
fn restored_radio_controls_required_fields_before_input_binding() {
    let mut descriptor = sample_descriptor();
    descriptor.fields[3].id = "operation".into();
    descriptor.fields[3].kind = EditionFieldKind::Radio {
        options: vec![
            crate::launcher::EditionRadioOption {
                value: "a".into(),
                label: "A".into(),
                visible_fields: vec!["output".into()],
            },
            crate::launcher::EditionRadioOption {
                value: "b".into(),
                label: "B".into(),
                visible_fields: vec![],
            },
        ],
    };
    descriptor.fields[3].default_value = "a".into();
    let mut state = EditionActionDialogState::default();
    state.open(descriptor);
    assert!(state.validate().is_err());
    assert_eq!(state.selected_operation_label(), Some("A"));
    assert_eq!(
        state.first_visible_input(None),
        Some(EDITION_ACTION_INPUT_KEYS[0])
    );
    state.update_history(
        BTreeMap::from([("operation".into(), vec!["b".into()])]),
        true,
    );
    assert!(state.validate().is_ok());
    assert_eq!(state.selected_operation_label(), Some("B"));
    assert_eq!(
        state.first_visible_input(None),
        Some(EDITION_ACTION_INPUT_KEYS[1])
    );
    state.result_details.push("previous mode".into());
    state.set_value("operation", "a".into());
    assert!(state.result_details.is_empty());
    assert!(state.validate().is_err());
}
