#![forbid(unsafe_code)]

//! Direct Zotero Reference Manager modal dialogs (`ZoteroCitation`, `ZoteroPrefs`, `ZoteroUnlinkConfirm`).

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    WeakEntity, Window, div,
};
use rocx_contracts::{ZoteroConnectionState, ZoteroLocatorLabel};
use rocx_i18n::Catalog;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::shell_dialogs::SettingsTab;

mod citation_picker;
mod prefs_unlink;

pub(in crate::ui::dialogs) use self::citation_picker::build_zotero_citation_dialog;
pub(in crate::ui::dialogs) use self::prefs_unlink::{
    build_zotero_prefs_dialog, build_zotero_unlink_dialog,
};

pub(super) const ZOTERO_CITATION_DIALOG_WIDTH_PX: f32 = 680.0;
pub(super) const ZOTERO_CITATION_DIALOG_HEIGHT_PX: f32 = 610.0;
pub(super) const ZOTERO_PREFS_DIALOG_WIDTH_PX: f32 = 560.0;
pub(super) const ZOTERO_PREFS_DIALOG_HEIGHT_PX: f32 = 480.0;
pub(super) const ZOTERO_UNLINK_DIALOG_WIDTH_PX: f32 = 460.0;
pub(super) const ZOTERO_UNLINK_DIALOG_HEIGHT_PX: f32 = 240.0;

pub(crate) const ALL_LOCATOR_LABELS: &[ZoteroLocatorLabel] = &[
    ZoteroLocatorLabel::Page,
    ZoteroLocatorLabel::Book,
    ZoteroLocatorLabel::Chapter,
    ZoteroLocatorLabel::Column,
    ZoteroLocatorLabel::Figure,
    ZoteroLocatorLabel::Folio,
    ZoteroLocatorLabel::Issue,
    ZoteroLocatorLabel::Line,
    ZoteroLocatorLabel::Note,
    ZoteroLocatorLabel::Opus,
    ZoteroLocatorLabel::Paragraph,
    ZoteroLocatorLabel::Part,
    ZoteroLocatorLabel::Section,
    ZoteroLocatorLabel::SubVerbo,
    ZoteroLocatorLabel::Verse,
    ZoteroLocatorLabel::Volume,
];

/// Returns the localization key for a CSL locator label.
#[must_use]
pub fn locator_label_key(label: ZoteroLocatorLabel) -> &'static str {
    match label {
        ZoteroLocatorLabel::Book => "dialogs.zotero.locator.book",
        ZoteroLocatorLabel::Chapter => "dialogs.zotero.locator.chapter",
        ZoteroLocatorLabel::Column => "dialogs.zotero.locator.column",
        ZoteroLocatorLabel::Figure => "dialogs.zotero.locator.figure",
        ZoteroLocatorLabel::Folio => "dialogs.zotero.locator.folio",
        ZoteroLocatorLabel::Issue => "dialogs.zotero.locator.issue",
        ZoteroLocatorLabel::Line => "dialogs.zotero.locator.line",
        ZoteroLocatorLabel::Note => "dialogs.zotero.locator.note",
        ZoteroLocatorLabel::Opus => "dialogs.zotero.locator.opus",
        ZoteroLocatorLabel::Page => "dialogs.zotero.locator.page",
        ZoteroLocatorLabel::Paragraph => "dialogs.zotero.locator.paragraph",
        ZoteroLocatorLabel::Part => "dialogs.zotero.locator.part",
        ZoteroLocatorLabel::Section => "dialogs.zotero.locator.section",
        ZoteroLocatorLabel::SubVerbo => "dialogs.zotero.locator.subVerbo",
        ZoteroLocatorLabel::Verse => "dialogs.zotero.locator.verse",
        ZoteroLocatorLabel::Volume => "dialogs.zotero.locator.volume",
    }
}

/// Returns the localization key describing a [`ZoteroConnectionState`].
#[must_use]
pub fn connection_state_label_key(state: ZoteroConnectionState) -> &'static str {
    match state {
        ZoteroConnectionState::ConnectedLocal => "zotero.status.connectedLocal",
        ZoteroConnectionState::LocalApiDisabled => "zotero.status.localApiDisabled",
        ZoteroConnectionState::ZoteroNotRunning => "zotero.status.notRunning",
        ZoteroConnectionState::ConnectedWebApi => "zotero.status.connectedWeb",
        ZoteroConnectionState::WebApiAuthFailed => "zotero.status.webAuthFailed",
        ZoteroConnectionState::BlockedByPolicy => "zotero.status.blockedByPolicy",
        ZoteroConnectionState::OfflineError => "zotero.status.offlineError",
    }
}

/// Flushes the currently active chip's input fields back into `cluster_items[selected_chip_index]`.
pub(super) fn flush_active_chip_inputs(view: &mut AppWorkspaceView, cx: &App) {
    let Some(idx) = view.dialog_host.zotero.selected_chip_index else {
        return;
    };
    let prefix = view.dialog_host.input_text("zotero.chip.prefix", cx);
    let locator = view.dialog_host.input_text("zotero.chip.locator", cx);
    let suffix = view.dialog_host.input_text("zotero.chip.suffix", cx);
    if let Some(item) = view.dialog_host.zotero.cluster_items.get_mut(idx) {
        item.prefix = (!prefix.is_empty()).then_some(prefix);
        item.locator = (!locator.trim().is_empty()).then(|| locator.trim().to_owned());
        item.suffix = (!suffix.is_empty()).then_some(suffix);
    }
}

/// Synchronizes draft chip inputs into GPUI `InputState` controls for the Quick Citation Picker.
pub(in crate::ui::dialogs) fn sync_zotero_chip_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let (prefix, locator, suffix) = ws
        .dialog_host
        .zotero
        .selected_chip_index
        .and_then(|idx| ws.dialog_host.zotero.cluster_items.get(idx))
        .map(|it| {
            (
                it.prefix.clone().unwrap_or_default(),
                it.locator.clone().unwrap_or_default(),
                it.suffix.clone().unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    ws.dialog_host
        .set_input_text("zotero.chip.prefix", &prefix, window, cx);
    ws.dialog_host
        .set_input_text("zotero.chip.locator", &locator, window, cx);
    ws.dialog_host
        .set_input_text("zotero.chip.suffix", &suffix, window, cx);
}

/// Renders a labeled OK/Cancel dialog footer with custom button text.
pub(super) fn custom_ok_cancel_footer<F1, F2>(
    id_prefix: &'static str,
    ok_label: String,
    cancel_label: String,
    on_ok: F1,
    on_cancel: F2,
    cx: &App,
) -> AnyElement
where
    F1: Fn(&mut Window, &mut App) + 'static,
    F2: Fn(&mut Window, &mut App) + 'static,
{
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new(SharedString::from(format!("{id_prefix}-cancel")))
                .small()
                .outline()
                .label(cancel_label)
                .on_click(move |_, window, app| on_cancel(window, app)),
        )
        .child(
            Button::new(SharedString::from(format!("{id_prefix}-ok")))
                .small()
                .primary()
                .label(ok_label)
                .on_click(move |_, window, app| on_ok(window, app)),
        )
        .into_any_element()
}

/// Renders the connection status badge with an optional quick link to `Settings -> References`.
pub(crate) fn render_connection_status_bar(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let z = &ws.dialog_host.zotero;
    let state = z
        .connection_status
        .as_ref()
        .map_or(ZoteroConnectionState::ZoteroNotRunning, |s| s.state);
    let label = if z.probing {
        cat.translate("zotero.status.checking")
    } else {
        cat.translate(connection_state_label_key(state))
    };
    let show_settings_link = matches!(
        state,
        ZoteroConnectionState::LocalApiDisabled
            | ZoteroConnectionState::WebApiAuthFailed
            | ZoteroConnectionState::ZoteroNotRunning
            | ZoteroConnectionState::OfflineError
    );
    let w_settings = weak.clone();
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .gap_2()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().foreground)
                .truncate()
                .child(label),
        )
        .when(show_settings_link, |el| {
            el.child(
                Button::new("zotero-open-settings-btn")
                    .xsmall()
                    .outline()
                    .label(cat.translate("dialogs.zotero.openSettings"))
                    .on_click(move |_, window, app| {
                        let _ = w_settings.update(app, |view, cx| {
                            view.dialog_host.pending_settings_tab = Some(SettingsTab::References);
                            view.state.chrome.active_dialog = ActiveDialog::Settings;
                            view.sync_active_dialog_to_window(window, cx);
                            cx.notify();
                        });
                    }),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests;
