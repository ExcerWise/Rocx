#![forbid(unsafe_code)]

//! `Settings -> References` tab for Direct Zotero Reference Manager configuration.

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div};
use rocx_contracts::{ZoteroConfig, ZoteroConnectionMode};
use rocx_i18n::Catalog;

use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::zotero_dialogs::connection_state_label_key;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::zotero_bridge::trigger_zotero_connection_probe;
use crate::zotero_secrets::{clear_zotero_api_key, has_zotero_api_key, save_zotero_api_key};

use super::{
    form_row, info_banner, input_control_full_width, render_checkbox_line,
    render_dropdown_selector, section_heading,
};

pub(super) fn build_settings_references_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let cfg = ws.state.session.zotero_config();
    let blocked = ws.state.session.policy().block_external_network;
    let has_saved_key = has_zotero_api_key(ws.state.profile.root());
    let mut items = Vec::new();

    if blocked {
        let msg = cat.translate("dialogs.settings.zoteroPolicyBlocked");
        items.extend(info_banner(Some(&msg), cx));
    }

    items.push(section_heading(
        cat.translate("dialogs.settings.zoteroHeading"),
        cx,
    ));

    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "settings-zotero-enabled",
        cat.translate("dialogs.settings.zoteroEnable"),
        cfg.enabled,
        move |&checked, _, app| {
            let _ = w_en.update(app, |view, cx| {
                let mut next = view.state.session.zotero_config().clone();
                next.enabled = checked;
                view.state.session.set_zotero_config(next);
                let _ = view.state.sync_and_persist_settings();
                cx.notify();
            });
        },
    ));

    let mode_opts = vec![
        (
            ZoteroConnectionMode::Auto,
            cat.translate("dialogs.settings.zoteroModeAuto"),
        ),
        (
            ZoteroConnectionMode::Local,
            cat.translate("dialogs.settings.zoteroModeLocal"),
        ),
        (
            ZoteroConnectionMode::WebApi,
            cat.translate("dialogs.settings.zoteroModeWeb"),
        ),
    ];
    let w_mode = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.settings.zoteroMode"),
        render_dropdown_selector(
            "settings-zotero-mode-dd",
            &mode_opts,
            cfg.mode,
            220.0,
            move |mode, _, app| {
                let _ = w_mode.update(app, |view, cx| {
                    let mut next = view.state.session.zotero_config().clone();
                    next.mode = mode;
                    view.state.session.set_zotero_config(next);
                    let _ = view.state.sync_and_persist_settings();
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    items.push(form_row(
        cat.translate("dialogs.settings.zoteroLocalUrl"),
        input_control_full_width(&ws.dialog_host, "settings.zotero.localEndpoint"),
        cx,
    ));

    let w_dir = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.settings.zoteroDataDir"),
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width(
                        &ws.dialog_host,
                        "settings.zotero.dataDir",
                    )),
            )
            .child(
                Button::new("settings-zotero-browse-dir")
                    .xsmall()
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("desktop.browse"))
                    .on_click(move |_, window, app| {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            let _ = w_dir.update(app, |view, cx| {
                                let text = dir.to_string_lossy().into_owned();
                                view.dialog_host.set_input_text(
                                    "settings.zotero.dataDir",
                                    &text,
                                    window,
                                    cx,
                                );
                                let mut next = view.state.session.zotero_config().clone();
                                next.zotero_data_dir = Some(text);
                                view.state.session.set_zotero_config(next);
                                let _ = view.state.sync_and_persist_settings();
                                cx.notify();
                            });
                        }
                    }),
            )
            .into_any_element(),
        cx,
    ));

    items.push(form_row(
        cat.translate("dialogs.settings.zoteroWebUserId"),
        input_control_full_width(&ws.dialog_host, "settings.zotero.webUserId"),
        cx,
    ));

    let w_save_key = weak.clone();
    let w_clear_key = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.settings.zoteroWebApiKey"),
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_2()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(
                                &ws.dialog_host,
                                "settings.zotero.webApiKey",
                            )),
                    )
                    .child(
                        Button::new("settings-zotero-save-key")
                            .xsmall()
                            .primary()
                            .label(cat.translate("dialogs.settings.zoteroSaveKey"))
                            .on_click(move |_, window, app| {
                                let _ = w_save_key.update(app, |view, cx| {
                                    let raw = view
                                        .dialog_host
                                        .input_text("settings.zotero.webApiKey", cx);
                                    if save_zotero_api_key(view.state.profile.root(), &raw).is_ok()
                                    {
                                        view.state.session.set_zotero_api_key(
                                            crate::zotero_secrets::load_zotero_api_key(
                                                view.state.profile.root(),
                                            ),
                                        );
                                        view.dialog_host.set_input_text(
                                            "settings.zotero.webApiKey",
                                            "",
                                            window,
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("settings-zotero-clear-key")
                            .xsmall()
                            .outline()
                            .label(cat.translate("dialogs.settings.zoteroClearKey"))
                            .on_click(move |_, window, app| {
                                let _ = w_clear_key.update(app, |view, cx| {
                                    let _ = clear_zotero_api_key(view.state.profile.root());
                                    view.state.session.set_zotero_api_key(None);
                                    view.dialog_host.set_input_text(
                                        "settings.zotero.webApiKey",
                                        "",
                                        window,
                                        cx,
                                    );
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(if has_saved_key {
                        cat.translate("dialogs.settings.zoteroKeyStored")
                    } else {
                        cat.translate("dialogs.settings.zoteroKeyNotStored")
                    }),
            )
            .into_any_element(),
        cx,
    ));

    items.push(form_row(
        cat.translate("dialogs.settings.zoteroTimeoutMs"),
        input_control_full_width(&ws.dialog_host, "settings.zotero.timeoutMs"),
        cx,
    ));
    items.push(form_row(
        cat.translate("dialogs.settings.zoteroDefaultStyle"),
        input_control_full_width(&ws.dialog_host, "settings.zotero.defaultStyle"),
        cx,
    ));
    items.push(form_row(
        cat.translate("dialogs.settings.zoteroDefaultLocale"),
        input_control_full_width(&ws.dialog_host, "settings.zotero.defaultLocale"),
        cx,
    ));

    let w_auto = weak.clone();
    items.push(render_checkbox_line(
        "settings-zotero-auto-refresh",
        cat.translate("dialogs.settings.zoteroAutoRefresh"),
        cfg.auto_refresh_on_insert,
        move |&checked, _, app| {
            let _ = w_auto.update(app, |view, cx| {
                let mut next = view.state.session.zotero_config().clone();
                next.auto_refresh_on_insert = checked;
                view.state.session.set_zotero_config(next);
                let _ = view.state.sync_and_persist_settings();
                cx.notify();
            });
        },
    ));

    let w_test = weak.clone();
    let status_label = ws
        .dialog_host
        .zotero
        .connection_status
        .as_ref()
        .map_or_else(String::new, |s| {
            cat.translate(connection_state_label_key(s.state))
        });
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(
                Button::new("settings-zotero-test-btn")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::RefreshCw))
                    .label(cat.translate("dialogs.settings.zoteroTestConnection"))
                    .on_click(move |_, _, app| {
                        let _ = w_test.update(app, |view, cx| {
                            let next = read_zotero_settings_from_inputs(view, cx);
                            view.state.session.set_zotero_config(next.clone());
                            let _ = view.state.sync_and_persist_settings();
                            trigger_zotero_connection_probe(view, Some(next), cx);
                        });
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(status_label),
            )
            .into_any_element(),
    );

    items
}

/// Reads non-secret Zotero settings from the active `Settings -> References` inputs.
pub(super) fn read_zotero_settings_from_inputs(
    view: &AppWorkspaceView,
    cx: &gpui_kit::App,
) -> ZoteroConfig {
    let mut cfg = view.state.session.zotero_config().clone();
    let local_ep = view
        .dialog_host
        .input_text("settings.zotero.localEndpoint", cx);
    if !local_ep.trim().is_empty() {
        cfg.local_endpoint = local_ep.trim().to_owned();
    }
    let data_dir = view.dialog_host.input_text("settings.zotero.dataDir", cx);
    cfg.zotero_data_dir = (!data_dir.trim().is_empty()).then(|| data_dir.trim().into());
    cfg.web_user_id = view
        .dialog_host
        .input_text("settings.zotero.webUserId", cx)
        .trim()
        .to_owned();
    if let Ok(ms) = view
        .dialog_host
        .input_text("settings.zotero.timeoutMs", cx)
        .trim()
        .parse::<u32>()
    {
        cfg.timeout_ms = ms;
    }
    let style = view
        .dialog_host
        .input_text("settings.zotero.defaultStyle", cx);
    if !style.trim().is_empty() {
        cfg.default_style_id = style.trim().to_owned();
    }
    let loc = view
        .dialog_host
        .input_text("settings.zotero.defaultLocale", cx);
    if !loc.trim().is_empty() {
        cfg.default_locale = loc.trim().to_owned();
    }
    cfg
}
