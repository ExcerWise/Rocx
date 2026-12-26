#![forbid(unsafe_code)]

//! Modal dialog for renaming the active `.workspace` profile.

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::h_flex;
use gpui_kit::{
    AnyElement, App, Context, IntoElement as _, ParentElement as _, Styled as _, Window,
};
use rocx_i18n::Catalog;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;

use super::{
    close_active_modal, error_banner, form_row, input_control_full_width, sync_input_pair,
};

pub(super) const RENAME_WORKSPACE_DIALOG_WIDTH_PX: f32 = 520.0;
pub(super) const RENAME_WORKSPACE_DIALOG_HEIGHT_PX: f32 = 220.0;
pub(crate) const NAME_INPUT_KEY: &str = "workspace.rename_name";

/// State backing [`ActiveDialog::RenameWorkspace`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameWorkspaceDialogState {
    pub name: String,
    pub validation_error: Option<String>,
}

impl RenameWorkspaceDialogState {
    /// Initializes dialog state prefilled with `current_name` and no validation error.
    #[must_use]
    pub fn open(current_name: String) -> Self {
        Self {
            name: current_name,
            validation_error: None,
        }
    }
}

pub(super) fn sync_rename_workspace_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let name = ws.dialog_host.rename_workspace.name.clone();
    sync_input_pair(ws, NAME_INPUT_KEY, &name, "", window, cx);
    Some(NAME_INPUT_KEY)
}

pub(super) fn build_rename_workspace_dialog(
    ws: &AppWorkspaceView,
    weak: gpui_kit::WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.rename_workspace;
    let field_label = ws
        .state
        .edition_hooks
        .workspace_menu(&ws.state.session)
        .map_or_else(
            || cat.translate("documentLibrary.rename.applyButton"),
            |m| m.rename_name_label.to_owned(),
        );
    let mut items = vec![form_row(
        field_label,
        input_control_full_width(&ws.dialog_host, NAME_INPUT_KEY),
        cx,
    )];
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_cancel = weak.clone();
    let w_ok = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("dlg-workspace-rename-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("dlg-workspace-rename")
                .primary()
                .label(cat.translate("documentLibrary.rename.applyButton"))
                .on_click(move |_, window, app| {
                    let _ = w_ok.update(app, |view, cx| {
                        if super::confirm_active_dialog(
                            view,
                            ActiveDialog::RenameWorkspace,
                            window,
                            cx,
                        ) {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
        )
        .into_any_element();
    (items, footer)
}

#[cfg(test)]
mod tests;
