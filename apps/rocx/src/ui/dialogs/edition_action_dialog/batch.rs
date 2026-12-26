//! Native input sets and cancellable work on independent documents.
use super::*;
use rocx_app_core::edition::EditionActionField;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Running {
    label: String,
    identity: Arc<()>,
    lifetime: Option<Arc<()>>,
}

impl EditionActionDialogState {
    pub(crate) fn stop_background_action(&mut self) {
        self.running = None;
    }
}

impl AppWorkspaceView {
    pub(crate) fn start_background_action(
        &mut self,
        slot: EditionActionSlot,
        button: Option<&EditionResultAction>,
        cx: &mut Context<Self>,
    ) -> bool {
        let st = self.dialog_host.edition_action_state(slot);
        if st.running.is_some() {
            return true;
        }
        let Some(action) = &st.action else {
            return false;
        };
        if let Some(b) = button {
            if !st.result_items.iter().any(|item| item.actions.contains(b)) {
                return false;
            }
        } else {
            if st.batch_report && st.sequence_action().is_none() {
                return true;
            }
            if st.sequence_action().is_some() {
                return false;
            }
        }
        let id = action.id.clone();
        let mut values = std::borrow::Cow::Borrowed(&st.values);
        if let Some(b) = button {
            values.to_mut().extend(b.values.clone());
        }
        let Some(job) = self.state.edition_hooks.background_action(
            &self.state.session,
            &self.state.profile,
            &id,
            &values,
        ) else {
            return false;
        };
        let identity = Arc::new(());
        let lifetime = Arc::new(());
        let token = Arc::downgrade(&lifetime);
        self.dialog_host.edition_action_state_mut(slot).running = Some(Running {
            identity: identity.clone(),
            label: job.label,
            lifetime: Some(lifetime),
        });
        cx.notify();
        let weak = cx.entity().downgrade();
        let task = cx
            .background_executor()
            .spawn(async move { (job.execute)(token) });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                let st = view.dialog_host.edition_action_state_mut(slot);
                if !st
                    .running
                    .as_ref()
                    .is_some_and(|r| Arc::ptr_eq(&r.identity, &identity))
                {
                    return;
                }
                st.running = None;
                match result {
                    Ok(result) => {
                        st.apply_result_success(&result.outcome, result.items);
                        st.batch_report = true;
                        let history = view.state.edition_hooks.ui_action_history(
                            &view.state.session,
                            &view.state.profile,
                            &id,
                        );
                        st.update_history(history, false);
                    }
                    Err(error) => st.clear_results_on_error(error),
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

pub(super) fn active_page(
    st: &EditionActionDialogState,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<(Vec<AnyElement>, AnyElement)> {
    if let Some(task) = &st.running {
        return Some(busy(task, slot, weak.clone(), cat, cx));
    }
    st.batch_report
        .then(|| report(st, slot, weak.clone(), cat, cx))
}

fn busy(
    task: &Running,
    slot: EditionActionSlot,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let body = vec![div().text_sm().child(task.label.clone()).into_any_element()];
    let mut footer = h_flex().flex_row_dir(cx).justify_flex_end().w_full();
    if task.lifetime.is_some() {
        footer = footer.child(
            Button::new("batch-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, _, app| {
                    let _ = weak.update(app, |view, cx| {
                        if let Some(r) =
                            &mut view.dialog_host.edition_action_state_mut(slot).running
                        {
                            r.lifetime = None;
                        }
                        cx.notify();
                    });
                }),
        );
    }
    (body, footer.into_any_element())
}

fn paths(raw: &str) -> Vec<PathBuf> {
    if raw.starts_with('[') {
        serde_json::from_str(raw).unwrap_or_default()
    } else if raw.is_empty() {
        Vec::new()
    } else {
        vec![PathBuf::from(raw)]
    }
}
fn caption(raw: &str) -> String {
    let files = paths(raw);
    match files.as_slice() {
        [] => String::new(),
        [one] => one.display().to_string(),
        [first, rest @ ..] => format!(
            "{}  +{}",
            first.file_name().unwrap_or_default().to_string_lossy(),
            rest.len()
        ),
    }
}

pub(super) fn file_set(
    field: &EditionActionField,
    st: &EditionActionDialogState,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let EditionFieldKind::FileSet {
        files_label,
        folder_label,
        filters,
    } = &field.kind
    else {
        return div().into_any_element();
    };
    let raw = st.values.get(&field.id).cloned().unwrap_or_default();
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    for (folder, label) in [(false, files_label), (true, folder_label)] {
        let weak = weak.clone();
        let field_id = field.id.clone();
        let initial = paths(&raw).into_iter().next();
        let filters = filters.clone();
        let button = Button::new(SharedString::from(format!("choose-{field_id}-{folder}")))
            .outline()
            .small()
            .icon(lucide_15_icon(if folder {
                IconName::Folder
            } else {
                IconName::FileText
            }))
            .label(label.clone())
            .on_click(move |_, win, app| {
                let _ = weak.update(app, |view, cx| {
                    if view.async_file_dialog_active {
                        return;
                    }
                    view.async_file_dialog_active = true;
                    let mut dialog = rfd::AsyncFileDialog::new().set_parent(win);
                    if let Some(path) =
                        initial
                            .as_deref()
                            .or(view.state.session.lifecycle().source_path.as_deref())
                        && let Some(start) = path.parent().filter(|p| p.is_absolute())
                        && let Ok(dir) = view.state.session.sandbox().resolve_read_dir(start)
                    {
                        dialog = dialog.set_directory(dir);
                    }
                    for (name, exts) in &filters {
                        dialog = dialog
                            .add_filter(name, &exts.iter().map(String::as_str).collect::<Vec<_>>());
                    }
                    let field = field_id.clone();
                    let weak = cx.entity().downgrade();
                    cx.spawn(async move |_, cx| {
                        let files = if folder {
                            dialog.pick_folder().await.map(|p| vec![p])
                        } else {
                            dialog.pick_files().await
                        };
                        let _ = weak.update(cx, |view, cx| {
                            view.async_file_dialog_active = false;
                            let st = view.dialog_host.edition_action_state_mut(slot);
                            if st.running.is_some()
                                || !st.action.as_ref().is_some_and(|a| {
                                    a.fields.iter().any(|f| {
                                        f.id == field
                                            && matches!(f.kind, EditionFieldKind::FileSet { .. })
                                    })
                                })
                            {
                                return;
                            }
                            if let Some(files) = files {
                                let paths: Vec<&Path> = files.iter().map(|p| p.path()).collect();
                                let value = match paths.as_slice() {
                                    [] => return,
                                    [one] => one.to_str().map(str::to_owned),
                                    _ => serde_json::to_string(&paths).ok(),
                                };
                                if let Some(value) = value {
                                    st.set_value(&field, value);
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                });
            });
        row = row.child(button);
    }
    if let Some(entries) = st.history.get(&field.id) {
        let labels: Vec<_> = entries.iter().map(|v| caption(v)).collect();
        let field = field.id.clone();
        let weak = weak.clone();
        let entries = entries.clone();
        let current = entries.iter().position(|v| v == &raw);
        row = row.child(render_dropdown_menu_with_label(
            SharedString::from(format!("sources-{field}")),
            caption(&raw),
            &labels,
            current,
            false,
            220.,
            move |i, _, app| {
                if let Some(value) = entries.get(i) {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host
                            .edition_action_state_mut(slot)
                            .set_value(&field, value.clone());
                        cx.notify();
                    });
                }
            },
            cx,
        ));
    }
    let mut body = v_flex().w_full().gap_1().child(row);
    if !raw.is_empty() && !st.history.contains_key(&field.id) {
        body = body.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(caption(&raw)),
        );
    }
    form_row(field.label.clone(), body.into_any_element(), cx)
}

fn report(
    st: &EditionActionDialogState,
    slot: EditionActionSlot,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let mut body = Vec::new();
    body.extend(info_banner(st.result_message.as_deref(), cx));
    let mut lines = v_flex().w_full().gap_1p5();
    for line in &st.result_details {
        lines = lines.child(render_detail_line(line, cx));
    }
    body.push(
        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .overflow_y_scrollbar()
            .child(lines)
            .into_any_element(),
    );
    let back = weak.clone();
    let mut footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("batch-back")
                .outline()
                .label(cat.translate("onboarding.back"))
                .on_click(move |_, _, app| {
                    let _ = back.update(app, |view, cx| {
                        view.dialog_host
                            .edition_action_state_mut(slot)
                            .clear_results();
                        cx.notify();
                    });
                }),
        );
    if let Some((_, action)) = st.sequence_action() {
        footer = footer.child(
            Button::new("batch-run")
                .primary()
                .label(action.label.clone())
                .on_click(move |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.execute_edition_action_for_slot(slot, win, cx)
                    });
                }),
        );
    } else {
        footer = footer.child(
            Button::new("batch-close")
                .primary()
                .label(cat.translate("common.close"))
                .on_click(move |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        close_edition_action_slot(view, slot, win, cx)
                    });
                }),
        );
    }
    (body, footer.into_any_element())
}

#[cfg(test)]
mod tests;
