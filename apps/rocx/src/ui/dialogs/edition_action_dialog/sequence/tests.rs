use super::*;
use rocx_app_core::edition::EditionSelectOption;

fn list() -> EditionSequence {
    EditionSequence {
        presets: vec![EditionSelectOption {
            label: "Preset".into(),
            value: "demo:a,finish".into(),
        }],
        steps: ["a", "b", "finish", "other"]
            .into_iter()
            .map(|key| EditionStep {
                key: key.into(),
                label: key.into(),
                detail: String::new(),
                fields: vec![],
                terminal: matches!(key, "finish" | "other"),
            })
            .collect(),
        input_label: "Input".into(),
        reset_label: "Reset".into(),
        add_label: "Add".into(),
    }
}

#[test]
fn edits_keep_terminal_last_and_skip_unavailable_actions() {
    let list = list();
    let raw = "demo:a,finish";
    let (_, items) = list.decode(raw).unwrap();
    assert_eq!(
        changed(raw, &items, Change::Add(&list.steps[1])).unwrap(),
        "demo:a,b,finish"
    );
    assert!(changed(raw, &items, Change::Add(&list.steps[0])).is_none());
    assert!(changed(raw, &items, Change::Add(&list.steps[3])).is_none());
    assert!(changed(raw, &items, Change::Down(0)).is_none());
    assert!(changed(raw, &items, Change::Up(1)).is_none());
    assert_eq!(changed(raw, &items, Change::Remove(1)).unwrap(), "demo:a");
    let (_, items) = list.decode("demo:a,b,finish").unwrap();
    assert_eq!(
        changed(raw, &items, Change::Up(1)),
        Some("demo:b,a,finish".into())
    );
    assert_eq!(
        changed(raw, &items, Change::Down(0)),
        Some("demo:b,a,finish".into())
    );
    for bad in [
        "missing",
        "demo:finish,b",
        "demo:a,a",
        "demo:gone",
        "gone:a",
    ] {
        assert!(list.decode(bad).is_none());
    }
}

#[test]
fn only_valid_selections_are_restored_and_only_current_results_can_fill_the_form() {
    let mut descriptor = super::super::tests::sample_descriptor();
    let field = &mut descriptor.fields[0];
    field.id = "steps".into();
    field.default_value = "demo:a,finish".into();
    field.kind = EditionFieldKind::Sequence(list());
    let mut dialog = EditionActionDialogState::default();
    dialog.open(descriptor);
    dialog.update_history(
        BTreeMap::from([("steps".into(), vec!["demo:gone".into()])]),
        true,
    );
    assert_eq!(dialog.values["steps"], "demo:a,finish");
    dialog.update_history(
        BTreeMap::from([(
            "steps".into(),
            vec!["demo:gone".into(), "demo:b".into(), "demo:a".into()],
        )]),
        true,
    );
    assert_eq!(dialog.values["steps"], "demo:b");
    let action = EditionResultAction {
        primary: true,
        fill_form: true,
        values: BTreeMap::from([("steps".into(), "demo:a".into())]),
        ..Default::default()
    };
    assert!(!dialog.fill_from_result("load", &action));
    dialog.result_items.push(EditionActionResultItem {
        id: "load".into(),
        actions: vec![action.clone()],
        ..Default::default()
    });
    assert_eq!(dialog.sequence_action(), Some(("load", &action)));
    assert!(dialog.fill_from_result("load", &action));
    assert_eq!(dialog.values["steps"], "demo:a");
    assert!(!dialog.fill_from_result("load", &action));
    assert!(dialog.sequence_action().is_none());
    let save = EditionResultAction {
        primary: true,
        save_as: Some("draft.json".into()),
        ..Default::default()
    };
    dialog.result_items.push(EditionActionResultItem {
        id: "save".into(),
        actions: vec![save.clone()],
        ..Default::default()
    });
    assert_eq!(dialog.sequence_action(), Some(("save", &save)));
    let mut restricted = dialog.clone();
    let mut refreshed = restricted.action.clone().unwrap();
    let EditionFieldKind::Sequence(sequence) = &mut refreshed.fields[0].kind else {
        unreachable!()
    };
    sequence.steps.retain(|s| s.key != "a");
    refreshed.fields[0].default_value = "demo:b".into();
    restricted.refresh_descriptor(refreshed);
    assert_eq!(restricted.values["steps"], "demo:b");
    assert!(restricted.sequence_action().is_none());
    dialog.set_value("steps", "demo:a,b".into());
    assert!(dialog.sequence_action().is_none());
}
