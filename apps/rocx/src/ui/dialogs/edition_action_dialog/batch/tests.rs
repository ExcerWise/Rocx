use super::*;
use rocx_app_core::edition::EditionSequence;
use rocx_app_core::edition::EditionStep;

#[test]
fn parameter_visibility_follows_the_selected_steps_and_rejects_bad_sequences() {
    let mut form = super::super::tests::sample_descriptor();
    let field = &mut form.fields[0];
    field.id = "steps".into();
    field.default_value = "preset:edit".into();
    field.kind = EditionFieldKind::Sequence(EditionSequence {
        presets: vec![EditionSelectOption {
            label: "Preset".into(),
            value: "preset:edit".into(),
        }],
        steps: ["edit", "send"]
            .into_iter()
            .map(|name| EditionStep {
                key: name.into(),
                label: name.into(),
                detail: String::new(),
                terminal: name == "send",
                fields: vec![format!("{name}-options")],
            })
            .collect(),
        input_label: "Input".into(),
        add_label: "Add".into(),
        reset_label: "Reset".into(),
    });
    let mut dialog = EditionActionDialogState::default();
    dialog.open(form.clone());
    assert!(is_field_visible_for_radios(
        &form,
        &dialog.values,
        "edit-options"
    ));
    assert!(!is_field_visible_for_radios(
        &form,
        &dialog.values,
        "send-options"
    ));
    dialog.set_value("steps", "preset:send".into());
    assert!(is_field_visible_for_radios(
        &form,
        &dialog.values,
        "send-options"
    ));
    assert!(!is_field_visible_for_radios(
        &form,
        &dialog.values,
        "edit-options"
    ));
    dialog.set_value("steps", "preset:unknown".into());
    assert!(!is_field_visible_for_radios(
        &form,
        &dialog.values,
        "send-options"
    ));
    assert!(!is_field_visible_for_radios(
        &form,
        &dialog.values,
        "edit-options"
    ));
    assert!(is_field_visible_for_radios(&form, &dialog.values, "source"));
}

#[test]
fn file_sets_restore_paths_without_showing_serialization_and_cancel_on_close() {
    let mut form = super::super::tests::sample_descriptor();
    form.fields[0].id = "source".into();
    form.fields[0].kind = EditionFieldKind::FileSet {
        files_label: "Files".into(),
        folder_label: "Folder".into(),
        filters: vec![],
    };
    let mut dialog = EditionActionDialogState::default();
    dialog.open(form);
    let multiple = serde_json::to_string(&["a, b.docx", "c.docx"]).unwrap();
    let recent = vec![multiple.clone(), "docs".into()];
    dialog.update_history(BTreeMap::from([("source".into(), recent.clone())]), true);
    assert_eq!(caption(&dialog.values["source"]), "a, b.docx  +1");
    assert_eq!(caption("docs"), "docs");
    assert_eq!(caption("["), "");
    assert_eq!(dialog.history["source"], recent);
    let lifetime = Arc::new(());
    let weak = Arc::downgrade(&lifetime);
    dialog.running = Some(Running {
        label: "Running".into(),
        identity: Arc::new(()),
        lifetime: Some(lifetime),
    });
    dialog.stop_background_action();
    assert!(weak.upgrade().is_none());
    dialog.batch_report = true;
    dialog.clear_results();
    assert!(!dialog.batch_report);
}

#[test]
fn sequence_action_ignores_structured_rows_with_badges_or_categories() {
    let mut form = super::super::tests::sample_descriptor();
    form.fields[0].kind = EditionFieldKind::Sequence(rocx_app_core::edition::EditionSequence {
        presets: vec![EditionSelectOption {
            label: "Preset".into(),
            value: "preset:a".into(),
        }],
        steps: vec![rocx_app_core::edition::EditionStep {
            key: "a".into(),
            label: "A".into(),
            detail: String::new(),
            terminal: false,
            fields: vec![],
        }],
        input_label: "Input".into(),
        add_label: "Add".into(),
        reset_label: "Reset".into(),
    });
    let mut dialog = EditionActionDialogState::default();
    dialog.open(form);
    let primary = EditionResultAction {
        label: "Run".into(),
        primary: true,
        ..Default::default()
    };
    dialog.result_items = vec![EditionActionResultItem {
        id: "confirm".into(),
        title: "Confirm".into(),
        actions: vec![primary.clone()],
        ..Default::default()
    }];
    assert!(dialog.sequence_action().is_some());
    dialog.result_items[0].badge = "PAUSED".into();
    assert!(dialog.sequence_action().is_none());
    dialog.result_items[0].badge.clear();
    dialog.result_items[0].category = Some("schedules".into());
    assert!(dialog.sequence_action().is_none());
}
