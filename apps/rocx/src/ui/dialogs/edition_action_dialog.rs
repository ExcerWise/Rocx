#![forbid(unsafe_code)]

//! Generic modal dialog state and renderer for edition-supplied [`EditionActionDescriptor`] forms.

use std::collections::BTreeMap;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    WeakEntity, Window, div, px,
};
use rocx_i18n::Catalog;

use crate::launcher::{
    EditionActionContext, EditionActionDescriptor, EditionActionOutcome, EditionFieldKind,
    EditionHooks,
};
use crate::profile::ProfilePaths;
use crate::state::DocumentWindowState;
use crate::ui::AppWorkspaceView;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, form_row, info_banner,
    input_control_full_width, mnemonics, option_pill, render_checkbox_line, section_heading,
};

/// Default window width (in logical pixels) for [`crate::state::ActiveDialog::EditionAction`].
pub(super) const EDITION_ACTION_DIALOG_WIDTH_PX: f32 = 580.0;
/// Default window height (in logical pixels) for [`crate::state::ActiveDialog::EditionAction`].
pub(super) const EDITION_ACTION_DIALOG_HEIGHT_PX: f32 = 540.0;
/// Maximum number of reusable text/secret input slots bound for edition actions.
pub(crate) const MAX_EDITION_ACTION_TEXT_FIELDS: usize = 8;

/// Static `DialogHost::inputs` keys reserved for edition-supplied text and secret fields.
pub(crate) const EDITION_ACTION_INPUT_KEYS: [&str; MAX_EDITION_ACTION_TEXT_FIELDS] = [
    "edition.field.0",
    "edition.field.1",
    "edition.field.2",
    "edition.field.3",
    "edition.field.4",
    "edition.field.5",
    "edition.field.6",
    "edition.field.7",
];

/// Modal form state backing [`crate::state::ActiveDialog::EditionAction`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionDialogState {
    /// Active action descriptor supplied by [`EditionHooks::ui_actions`].
    pub action: Option<EditionActionDescriptor>,
    /// Current field values keyed by [`crate::launcher::EditionActionField::id`].
    pub values: BTreeMap<String, String>,
    /// Validation or execution error rendered in the modal banner.
    pub validation_error: Option<String>,
    /// Last successful execution status message.
    pub result_message: Option<String>,
    /// Detailed lines returned by the last execution outcome.
    pub result_details: Vec<String>,
}

impl EditionActionDialogState {
    /// Seeds modal state for `descriptor` with default field values and clears prior output.
    pub fn open(&mut self, descriptor: EditionActionDescriptor) {
        let mut values = BTreeMap::new();
        for field in &descriptor.fields {
            values.insert(field.id.clone(), field.default_value.clone());
        }
        self.action = Some(descriptor);
        self.values = values;
        self.validation_error = None;
        self.result_message = None;
        self.result_details.clear();
    }

    /// Updates the field identified by `field_id` and clears stale errors.
    pub fn set_value(&mut self, field_id: &str, value: String) {
        self.values.insert(field_id.to_owned(), value);
        self.validation_error = None;
    }

    /// Updates the `slot_idx`-th text/secret field (matching [`EDITION_ACTION_INPUT_KEYS`]).
    pub fn set_text_slot(&mut self, slot_idx: usize, value: String) {
        let Some(action) = self.action.as_ref() else {
            return;
        };
        let target_id = action
            .fields
            .iter()
            .filter(|f| matches!(f.kind, EditionFieldKind::Text | EditionFieldKind::Secret))
            .nth(slot_idx)
            .map(|f| f.id.clone());
        if let Some(field_id) = target_id {
            self.set_value(&field_id, value);
        }
    }

    /// Returns the ordered `(slot_key, field_id, value, placeholder)` bindings for text/secret fields.
    #[must_use]
    pub fn text_slot_bindings(&self) -> Vec<(&'static str, &str, &str, &str)> {
        let Some(action) = self.action.as_ref() else {
            return Vec::new();
        };
        action
            .fields
            .iter()
            .filter(|f| matches!(f.kind, EditionFieldKind::Text | EditionFieldKind::Secret))
            .zip(EDITION_ACTION_INPUT_KEYS.iter().copied())
            .map(|(field, key)| {
                let value = self
                    .values
                    .get(&field.id)
                    .map_or(field.default_value.as_str(), String::as_str);
                (key, field.id.as_str(), value, field.placeholder.as_str())
            })
            .collect()
    }

    /// Validates required fields and returns the active [`EditionActionDescriptor::id`].
    pub fn validate(&self) -> Result<&str, String> {
        let action = self
            .action
            .as_ref()
            .ok_or_else(|| "no active edition action".to_owned())?;
        for field in &action.fields {
            if field.required
                && self
                    .values
                    .get(&field.id)
                    .is_none_or(|val| val.trim().is_empty())
            {
                return Err(format!("'{}' is required.", field.label));
            }
        }
        Ok(action.id.as_str())
    }

    /// Validates inputs and executes the active action against `hooks`, recording outcome lines.
    pub fn execute(
        &mut self,
        hooks: &dyn EditionHooks,
        session: &mut rocx_commands::EditorSession,
        profile: &ProfilePaths,
        library: Option<&mut crate::document_library::DocumentLibraryState>,
    ) -> Result<EditionActionOutcome, String> {
        let action_id = match self.validate() {
            Ok(id) => id.to_owned(),
            Err(err) => {
                self.validation_error = Some(err.clone());
                self.result_message = None;
                self.result_details.clear();
                return Err(err);
            }
        };
        let ctx = EditionActionContext {
            session,
            profile,
            values: &self.values,
        };
        let res = if let Some(lib) = library
            && hooks
                .library_action(ctx.session)
                .is_some_and(|action| action.id == action_id)
        {
            hooks.execute_library_action(ctx, &lib.selected_paths, &mut lib.edition_filter)
        } else {
            hooks.execute_ui_action(&action_id, ctx)
        };
        match res {
            Ok(outcome) => {
                self.validation_error = None;
                self.result_message = Some(outcome.status_message.clone());
                self.result_details = outcome.details.clone();
                Ok(outcome)
            }
            Err(err) => {
                self.validation_error = Some(err.clone());
                self.result_message = None;
                self.result_details.clear();
                Err(err)
            }
        }
    }
}

/// Runs [`EditionActionDialogState::execute`] on `state` and populates its status banner.
pub(crate) fn execute_edition_action_state(
    state: &mut DocumentWindowState,
    dialog: &mut EditionActionDialogState,
) -> Result<EditionActionOutcome, String> {
    let hooks = std::sync::Arc::clone(&state.edition_hooks);
    let profile = state.profile.clone();
    let lib = &mut state.chrome.document_library;
    let outcome = dialog.execute(
        hooks.as_ref(),
        &mut state.session,
        &profile,
        lib.visible.then_some(lib),
    )?;
    state.chrome.last_status_banner = Some(outcome.status_message.clone());
    Ok(outcome)
}

fn checkbox_is_true(raw: Option<&String>, default: &str) -> bool {
    let effective = raw.map_or(default, String::as_str).trim();
    effective.eq_ignore_ascii_case("true")
        || effective == "1"
        || effective.eq_ignore_ascii_case("yes")
}

pub(super) fn build_edition_action_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.edition_action;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.result_message.as_deref(), cx));

    let Some(action) = st.action.as_ref() else {
        body.push(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("revisions.formattingDetails.none"))
                .into_any_element(),
        );
        let w_cancel = weak;
        let footer = super::dialog_footer_close_only(cat, cx, move |win, app| {
            let _ = w_cancel.update(app, |view, app_cx| {
                close_active_modal(view, win, app_cx);
            });
        });
        return (body, footer);
    };

    if !action.description.trim().is_empty() {
        body.push(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(cx.theme().muted_foreground)
                .child(action.description.clone())
                .into_any_element(),
        );
    }

    let mut fields_col = v_flex().w_full().gap_2();
    let mut text_slot = 0usize;
    for field in &action.fields {
        let field_id = field.id.clone();
        match &field.kind {
            EditionFieldKind::Text | EditionFieldKind::Secret => {
                if let Some(&input_key) = EDITION_ACTION_INPUT_KEYS.get(text_slot) {
                    text_slot += 1;
                    let label = if field.required {
                        format!("{} *", field.label)
                    } else {
                        field.label.clone()
                    };
                    let control = input_control_full_width(&ws.dialog_host, input_key);
                    fields_col = fields_col.child(form_row(label, control, cx));
                }
            }
            EditionFieldKind::Checkbox => {
                let checked = checkbox_is_true(st.values.get(&field.id), &field.default_value);
                let w_cb = weak.clone();
                let cb_id = SharedString::from(format!("edition-cb-{}", field.id));
                fields_col = fields_col.child(render_checkbox_line(
                    cb_id,
                    field.label.clone(),
                    checked,
                    move |_, _, app| {
                        let fid = field_id.clone();
                        let next = if checked { "false" } else { "true" };
                        let _ = w_cb.update(app, |view, view_cx| {
                            view.dialog_host
                                .edition_action
                                .set_value(&fid, next.to_owned());
                            view_cx.notify();
                        });
                    },
                ));
            }
            EditionFieldKind::Select { options } => {
                let active_val = st
                    .values
                    .get(&field.id)
                    .map_or(field.default_value.as_str(), String::as_str);
                let mut pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
                for (opt_idx, opt) in options.iter().enumerate() {
                    let selected = active_val == opt.value;
                    let fid = field_id.clone();
                    let next_val = opt.value.clone();
                    let w_opt = weak.clone();
                    let pill_id = SharedString::from(format!("edition-opt-{}-{opt_idx}", field.id));
                    pills = pills.child(
                        option_pill(pill_id, opt.label.clone(), selected, cx).on_click(
                            move |_, _, app| {
                                let fid_inner = fid.clone();
                                let val_inner = next_val.clone();
                                let _ = w_opt.update(app, |view, view_cx| {
                                    view.dialog_host
                                        .edition_action
                                        .set_value(&fid_inner, val_inner);
                                    view_cx.notify();
                                });
                            },
                        ),
                    );
                }
                fields_col = fields_col.child(form_row(field.label.clone(), pills, cx));
            }
        }
    }

    if !st.result_details.is_empty() {
        let heading = ws
            .state
            .edition_hooks
            .library_action(&ws.state.session)
            .filter(|entry| entry.id == action.id)
            .map_or("Details", |entry| entry.details);
        fields_col = fields_col.child(section_heading(heading, cx));
        let mut details_box = v_flex()
            .w_full()
            .p_2()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary);
        for line in &st.result_details {
            details_box = details_box.child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .child(line.clone()),
            );
        }
        fields_col = fields_col.child(details_box);
    }

    body.push(
        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .overflow_y_scrollbar()
            .child(fields_col)
            .into_any_element(),
    );

    let submit_text = if action.submit_label.trim().is_empty() {
        cat.translate("common.apply")
    } else {
        action.submit_label.clone()
    };
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    let w_run = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-close",
                Some('C'),
                &cat.translate("common.close"),
                show_mnemonics,
                cx,
            )
            .outline()
            .on_click(move |_, win, app| {
                let _ = w_close.update(app, |view, app_cx| {
                    close_active_modal(view, win, app_cx);
                });
            }),
        )
        .child(
            Button::new("dlg-edition-run")
                .primary()
                .label(submit_text)
                .on_click(move |_, win, app| {
                    let _ = w_run.update(app, |view, app_cx| {
                        view.execute_active_edition_action(win, app_cx);
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn sync_edition_action_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let bindings: Vec<(&'static str, String, String)> = ws
        .dialog_host
        .edition_action
        .text_slot_bindings()
        .into_iter()
        .map(|(key, _, val, ph)| (key, val.to_owned(), ph.to_owned()))
        .collect();
    let first_key = bindings.first().map(|(k, _, _)| *k);
    for (key, val, ph) in bindings {
        super::sync_input_pair(ws, key, &val, &ph, window, cx);
    }
    first_key
}

#[cfg(test)]
mod tests;
