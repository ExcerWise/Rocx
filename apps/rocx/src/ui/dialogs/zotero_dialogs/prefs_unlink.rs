use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};
use rocx_commands::CommandRequest;
use rocx_contracts::{CommandId, ZoteroNoteType};
use rocx_i18n::Catalog;
use rocx_zotero::CslStyleRegistry;
use serde_json::json;

use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::zotero_bridge::sync_zotero_document_state;

use super::super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_dialog_commands, close_active_modal, error_banner, form_row,
    info_banner, input_control_full_width, render_checkbox_line, render_radio_selector,
    scrollable_tab_panel, section_heading,
};
use super::custom_ok_cancel_footer;

/// Builds the Document Preferences modal (`ActiveDialog::ZoteroPrefs`).
pub(in crate::ui::dialogs) fn build_zotero_prefs_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let z = &ws.dialog_host.zotero;
    let live_filter = ws.dialog_host.input_text("zotero.prefs.styleFilter", cx);
    let needle = live_filter.trim().to_ascii_lowercase();
    let mut items = Vec::new();
    items.extend(error_banner(z.error_message.as_deref(), cx));
    items.push(section_heading(cat.translate("dialogs.zotero.style"), cx));
    items.push(input_control_full_width(
        &ws.dialog_host,
        "zotero.prefs.styleFilter",
    ));

    let mut style_list = v_flex()
        .id("zotero-styles-scroll")
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, style) in z.styles.iter().enumerate() {
        if !needle.is_empty()
            && !style.title.to_ascii_lowercase().contains(&needle)
            && !style.id.to_ascii_lowercase().contains(&needle)
        {
            continue;
        }
        let selected = z.prefs_style_id == style.id;
        let sid = style.id.clone();
        let w_pick = weak.clone();
        style_list = style_list.child(
            div()
                .id(("zotero-style-row", idx))
                .w_full()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .truncate()
                .when(selected, |el| {
                    el.bg(cx.theme().accent)
                        .text_color(cx.theme().accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .on_click(move |_, _, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.dialog_host.zotero.prefs_style_id = sid.clone();
                        cx.notify();
                    });
                })
                .child(style.title.clone()),
        );
    }
    items.push(
        div()
            .w_full()
            .h(px(160.0))
            .flex_shrink_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .overflow_hidden()
            .child(style_list)
            .into_any_element(),
    );

    let w_import = weak.clone();
    items.push(
        Button::new("zotero-import-csl-btn")
            .small()
            .outline()
            .icon(lucide_15_icon(IconName::FolderOpen))
            .label(cat.translate("dialogs.zotero.importCsl"))
            .on_click(move |_, _, app| {
                let picked = rfd::FileDialog::new()
                    .add_filter("CSL", &["csl"])
                    .pick_file();
                if let Some(path) = picked {
                    let _ = w_import.update(app, |view, cx| {
                        import_csl_file(view, &path, cx);
                    });
                }
            })
            .into_any_element(),
    );

    items.push(form_row(
        cat.translate("dialogs.zotero.locale"),
        input_control_full_width(&ws.dialog_host, "zotero.prefs.locale"),
        cx,
    ));

    let note_opts = [
        (
            ZoteroNoteType::Footnotes,
            cat.translate("dialogs.zotero.footnotes"),
        ),
        (
            ZoteroNoteType::Endnotes,
            cat.translate("dialogs.zotero.endnotes"),
        ),
    ];
    let w_note = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.zotero.noteDisplay"),
        render_radio_selector(
            "zotero-note-type",
            &note_opts,
            z.prefs_note_type,
            true,
            move |nt, _, app| {
                let _ = w_note.update(app, |view, cx| {
                    view.dialog_host.zotero.prefs_note_type = nt;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let w_abbr = weak.clone();
    items.push(render_checkbox_line(
        "zotero-auto-abbr",
        cat.translate("dialogs.zotero.autoJournalAbbr"),
        z.prefs_auto_abbr,
        move |&checked, _, app| {
            let _ = w_abbr.update(app, |view, cx| {
                view.dialog_host.zotero.prefs_auto_abbr = checked;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = custom_ok_cancel_footer(
        "zotero-prefs",
        cat.translate("formPicker.apply"),
        cat.translate("update.cancel"),
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let locale = view.dialog_host.input_text("zotero.prefs.locale", cx);
                let style_id = view.dialog_host.zotero.prefs_style_id.clone();
                let note_type = match view.dialog_host.zotero.prefs_note_type {
                    ZoteroNoteType::Footnotes => "footnotes",
                    ZoteroNoteType::Endnotes => "endnotes",
                };
                let auto_abbr = view.dialog_host.zotero.prefs_auto_abbr;
                if let Ok(id) = CommandId::new("zotero.setDocumentPrefs") {
                    let req = CommandRequest::new(
                        id,
                        json!({
                            "styleId": style_id,
                            "locale": locale,
                            "noteType": note_type,
                            "automaticJournalAbbreviations": auto_abbr,
                            "reformat": true,
                        }),
                    );
                    match apply_dialog_commands(view, &[req], window, cx) {
                        Ok(()) => {
                            sync_zotero_document_state(view);
                            close_active_modal(view, window, cx);
                        }
                        Err(err) => {
                            view.dialog_host.zotero.error_message = Some(err);
                            cx.notify();
                        }
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                close_active_modal(view, window, cx);
            });
        },
        cx,
    );
    (
        vec![scrollable_tab_panel("zotero-prefs-scroll", items)],
        footer,
    )
}

fn import_csl_file(
    view: &mut AppWorkspaceView,
    path: &std::path::Path,
    cx: &mut Context<AppWorkspaceView>,
) {
    let xml = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            view.dialog_host.zotero.error_message = Some(err.to_string());
            cx.notify();
            return;
        }
    };
    let cfg = view.state.session.zotero_config();
    let registry = CslStyleRegistry::from_config(cfg, view.state.session.zotero_profile_dir());
    match registry.import_csl_xml(&xml) {
        Ok(desc) => {
            view.dialog_host.zotero.prefs_style_id = desc.id;
            view.dialog_host.zotero.styles = registry.list_available_styles();
            view.dialog_host.zotero.error_message = None;
        }
        Err(err) => {
            view.dialog_host.zotero.error_message = Some(err.to_string());
        }
    }
    cx.notify();
}

/// Builds the Unlink Citations confirmation modal (`ActiveDialog::ZoteroUnlinkConfirm`).
pub(in crate::ui::dialogs) fn build_zotero_unlink_dialog(
    _ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let msg = cat.translate("dialogs.zotero.unlinkWarning");
    let body: Vec<AnyElement> = info_banner(Some(&msg), cx).into_iter().collect();
    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = custom_ok_cancel_footer(
        "zotero-unlink",
        cat.translate("dialogs.zotero.unlinkConfirm"),
        cat.translate("update.cancel"),
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                if let Ok(id) = CommandId::new("zotero.unlinkCitations") {
                    let req = CommandRequest::new(id, json!({}));
                    let _ = apply_dialog_commands(view, &[req], window, cx);
                    sync_zotero_document_state(view);
                }
                close_active_modal(view, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                close_active_modal(view, window, cx);
            });
        },
        cx,
    );
    (body, footer)
}
