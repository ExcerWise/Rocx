//! A compact preset picker with keyboard-accessible controls for each step.
use rocx_app_core::edition::{EditionActionField, EditionSequence, EditionStep};

use super::*;

impl EditionActionDialogState {
    /// A single next step belongs in the fixed footer, even on a small display.
    /// Both Enter and the primary button go through the same dispatch path.
    pub(crate) fn sequence_action(&self) -> Option<(&str, &EditionResultAction)> {
        let [item] = self.result_items.as_slice() else {
            return None;
        };
        let [button] = item.actions.as_slice() else {
            return None;
        };
        if !button.primary || !item.badge.is_empty() || item.category.is_some() {
            return None;
        }
        self.action
            .as_ref()?
            .fields
            .iter()
            .any(|f| matches!(f.kind, EditionFieldKind::Sequence(_)))
            .then_some((item.id.as_str(), button))
    }
}

enum Change<'a> {
    Up(usize),
    Down(usize),
    Remove(usize),
    Add(&'a EditionStep),
}

fn changed(raw: &str, steps: &[&EditionStep], change: Change<'_>) -> Option<String> {
    let mut keys: Vec<_> = steps.iter().map(|s| s.key.as_str()).collect();
    let movable = steps.len() - usize::from(steps.last().is_some_and(|s| s.terminal));
    match change {
        Change::Up(i) if i > 0 && i < movable => keys.swap(i, i - 1),
        Change::Down(i) if i + 1 < movable => keys.swap(i, i + 1),
        Change::Remove(i) if i < steps.len() => {
            keys.remove(i);
        }
        Change::Add(step)
            if !keys.contains(&step.key.as_str()) && (!step.terminal || movable == steps.len()) =>
        {
            keys.insert(movable, &step.key);
        }
        _ => return None,
    }
    let (preset, _) = raw.split_once(':')?;
    Some(format!("{preset}:{}", keys.join(",")))
}

struct Controls<'a> {
    field: &'a str,
    slot: EditionActionSlot,
    weak: &'a WeakEntity<AppWorkspaceView>,
}

impl Controls<'_> {
    fn button(&self, id: &str, icon: IconName, label: &str, value: String) -> Button {
        let weak = self.weak.clone();
        let field = self.field.to_owned();
        let slot = self.slot;
        Button::new(SharedString::from(format!("sequence-{field}-{id}")))
            .small()
            .outline()
            .icon(lucide_15_icon(icon))
            .tooltip(label.to_owned())
            .accessibility_label(label.to_owned())
            .on_click(move |_, _, app| {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host
                        .edition_action_state_mut(slot)
                        .set_value(&field, value.clone());
                    cx.notify();
                });
            })
    }

    fn picker(&self, list: &EditionSequence, index: usize, current: &str, cx: &App) -> AnyElement {
        let options: Vec<_> = list.presets.iter().map(|p| p.label.clone()).collect();
        let values: Vec<_> = list.presets.iter().map(|p| p.value.clone()).collect();
        let weak = self.weak.clone();
        let field = self.field.to_owned();
        let slot = self.slot;
        let draft = current.to_owned();
        let current_key = values[index].clone();
        render_dropdown_menu_with_label(
            SharedString::from(format!("preset-{field}")),
            options[index].clone(),
            &options,
            Some(index),
            false,
            210.,
            move |next, _, app| {
                let Some(next_key) = values.get(next) else {
                    return;
                };
                let _ = weak.update(app, |view, cx| {
                    let dialog = view.dialog_host.edition_action_state_mut(slot);
                    dialog
                        .sequence_drafts
                        .insert((field.clone(), current_key.clone()), draft.clone());
                    let value = dialog
                        .sequence_drafts
                        .get(&(field.clone(), next_key.clone()))
                        .unwrap_or(next_key);
                    dialog.set_value(&field, value.clone());
                    cx.notify();
                });
            },
            cx,
        )
    }
}

pub(super) fn render(
    field: &EditionActionField,
    list: &EditionSequence,
    st: &EditionActionDialogState,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let raw = st.values.get(&field.id).unwrap_or(&field.default_value);
    let Some((index, steps)) = list.decode(raw) else {
        return div().into_any_element();
    };
    let controls = Controls {
        field: &field.id,
        slot,
        weak,
    };
    let mut preset = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(controls.picker(list, index, raw, cx));
    let initial = &list.presets[index].value;
    if raw != initial {
        preset = preset.child(
            controls
                .button(
                    "reset",
                    IconName::ListRestart,
                    &list.reset_label,
                    initial.clone(),
                )
                .label(list.reset_label.clone()),
        );
    }
    let mut body = v_flex()
        .w_full()
        .gap_1()
        .child(form_row(field.label.clone(), preset.into_any_element(), cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .items_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(lucide_15_icon(IconName::FileText))
                .child(list.input_label.clone()),
        );
    for (i, step) in steps.iter().enumerate() {
        let mut actions = h_flex().flex_row_dir(cx).items_center().gap_1();
        for (id, icon, label, change) in [
            (
                "up",
                IconName::ArrowUp,
                "dialogs.multiOpenPrompt.moveUp",
                Change::Up(i),
            ),
            (
                "down",
                IconName::ArrowDown,
                "dialogs.multiOpenPrompt.moveDown",
                Change::Down(i),
            ),
            (
                "remove",
                IconName::Trash,
                "common.remove",
                Change::Remove(i),
            ),
        ] {
            if let Some(value) = changed(raw, &steps, change) {
                let label = format!("{} · {}", cat.translate(label), step.label);
                actions = actions.child(controls.button(&format!("{id}-{i}"), icon, &label, value));
            }
        }
        body = body.child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .gap_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .px_2()
                .py_1()
                .child(
                    div()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(cx.theme().secondary)
                        .text_sm()
                        .child((i + 1).to_string()),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_sm().child(step.label.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(step.detail.clone()),
                        ),
                )
                .child(actions),
        );
    }
    let mut additions = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    let mut any = false;
    for step in &list.steps {
        if let Some(value) = changed(raw, &steps, Change::Add(step)) {
            any = true;
            let label = format!("{} · {}", list.add_label, step.label);
            additions = additions.child(
                controls
                    .button(&format!("add-{}", step.key), IconName::Plus, &label, value)
                    .label(step.label.clone()),
            );
        }
    }
    if any {
        body = body.child(additions);
    }
    body.into_any_element()
}

#[cfg(test)]
mod tests;
