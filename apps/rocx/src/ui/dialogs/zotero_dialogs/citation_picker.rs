use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};
use rocx_commands::CommandRequest;
use rocx_contracts::{CommandId, ZoteroCitationItem, ZoteroLocatorLabel};
use rocx_i18n::Catalog;
use serde_json::json;

use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::zotero_bridge::{sync_zotero_document_state, trigger_zotero_search};

use super::super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_dialog_commands, close_active_modal, error_banner, form_row,
    input_control_full_width, render_checkbox_line, render_dropdown_selector,
};
use super::{
    ALL_LOCATOR_LABELS, custom_ok_cancel_footer, flush_active_chip_inputs, locator_label_key,
    render_connection_status_bar, sync_zotero_chip_inputs,
};

/// Builds the Quick Citation Picker modal (`ActiveDialog::ZoteroCitation`).
pub(in crate::ui::dialogs) fn build_zotero_citation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let z = &ws.dialog_host.zotero;
    let is_edit = z.editing_begin_fld_char_id.is_some();
    let mut body = Vec::new();
    body.push(render_connection_status_bar(ws, &weak, cat, cx));
    body.extend(error_banner(z.error_message.as_deref(), cx));

    let w_search = weak.clone();
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width(
                        &ws.dialog_host,
                        "zotero.citation.search",
                    )),
            )
            .child(
                Button::new("zotero-citation-search-btn")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::Search))
                    .label(cat.translate("dialogs.zotero.search"))
                    .on_click(move |_, _, app| {
                        let _ = w_search.update(app, |view, cx| {
                            let q = view.dialog_host.input_text("zotero.citation.search", cx);
                            let col = view.dialog_host.zotero.selected_collection_key.clone();
                            let grp = view.dialog_host.zotero.selected_group_id.clone();
                            trigger_zotero_search(view, q, col, grp, cx);
                        });
                    }),
            )
            .into_any_element(),
    );

    body.push(render_search_results_list(ws, &weak, cat, cx));
    body.push(render_cluster_chips_row(ws, &weak, cat, cx));
    if let Some(sel_idx) = z.selected_chip_index
        && let Some(item) = z.cluster_items.get(sel_idx)
    {
        body.push(render_chip_inspector(ws, item, sel_idx, &weak, cat, cx));
    }

    let preview_text = if z.live_preview.is_empty() {
        cat.translate("dialogs.zotero.previewEmpty")
    } else {
        z.live_preview.clone()
    };
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .w_full()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.zotero.preview")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .truncate()
                    .child(preview_text),
            )
            .into_any_element(),
    );

    let ok_label = if is_edit {
        cat.translate("dialogs.zotero.updateCitation")
    } else {
        cat.translate("dialogs.zotero.insertCitation")
    };
    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = custom_ok_cancel_footer(
        "zotero-cit",
        ok_label,
        cat.translate("update.cancel"),
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                commit_zotero_citation_dialog(view, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                view.dialog_host.zotero.reset_citation_draft();
                close_active_modal(view, window, cx);
            });
        },
        cx,
    );
    (body, footer)
}

fn render_search_results_list(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let z = &ws.dialog_host.zotero;
    let mut list = v_flex()
        .id("zotero-results-scroll")
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    if z.search_results.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1p5()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(if z.searching {
                    cat.translate("dialogs.zotero.searching")
                } else {
                    cat.translate("dialogs.zotero.noResults")
                }),
        );
    } else {
        for (idx, item) in z.search_results.iter().enumerate() {
            let cloned = item.clone();
            let w_add = weak.clone();
            let subtitle = format!(
                "{}{}{}",
                item.creators_display,
                if !item.creators_display.is_empty() && !item.year.is_empty() {
                    " · "
                } else {
                    ""
                },
                item.year
            );
            list = list.child(
                h_flex()
                    .id(("zotero-res-row", idx))
                    .flex_row_dir(cx)
                    .items_center()
                    .justify_between()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .gap_2()
                    .hover(|s| s.bg(cx.theme().accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(gpui_kit::relative(1.4))
                                    .truncate()
                                    .child(item.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(gpui_kit::relative(1.3))
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .when(item.from_document_cache, |el| {
                        el.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(cat.translate("dialogs.zotero.documentCacheBadge")),
                        )
                    })
                    .child(
                        Button::new(("zotero-add-item-btn", idx))
                            .xsmall()
                            .outline()
                            .label(cat.translate("dialogs.zotero.add"))
                            .on_click(move |_, window, app| {
                                let _ = w_add.update(app, |view, cx| {
                                    flush_active_chip_inputs(view, cx);
                                    let next_id =
                                        (view.dialog_host.zotero.cluster_items.len() + 1) as u64;
                                    let cit_item = ZoteroCitationItem {
                                        id: json!(next_id),
                                        uris: vec![cloned.uri.clone()],
                                        item_data: cloned.csl_json.clone(),
                                        label: Some(ZoteroLocatorLabel::Page),
                                        ..ZoteroCitationItem::default()
                                    };
                                    view.dialog_host.zotero.cluster_items.push(cit_item);
                                    let sel = view.dialog_host.zotero.cluster_items.len() - 1;
                                    view.dialog_host.zotero.selected_chip_index = Some(sel);
                                    recompute_view_preview(view);
                                    sync_zotero_chip_inputs(view, window, cx);
                                    cx.notify();
                                });
                            }),
                    ),
            );
        }
    }

    div()
        .w_full()
        .h(px(165.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

fn recompute_view_preview(view: &mut AppWorkspaceView) {
    let cfg = view.state.session.zotero_config().clone();
    let pdir = view
        .state
        .session
        .zotero_profile_dir()
        .map(std::path::Path::to_path_buf);
    view.dialog_host
        .zotero
        .recompute_preview(&cfg, pdir.as_deref());
}

fn render_cluster_chips_row(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let z = &ws.dialog_host.zotero;
    if z.cluster_items.is_empty() {
        return div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.zotero.emptyCluster"))
            .into_any_element();
    }
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5().w_full();
    let len = z.cluster_items.len();
    for (idx, item) in z.cluster_items.iter().enumerate() {
        let selected = z.selected_chip_index == Some(idx);
        let title = item
            .item_data
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?");
        let short = title.chars().take(24).collect::<String>();
        let w_sel = weak.clone();
        let w_left = weak.clone();
        let w_right = weak.clone();
        let w_del = weak.clone();
        row = row.child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(if selected {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if selected {
                    cx.theme().accent
                } else {
                    cx.theme().secondary
                })
                .child(
                    div()
                        .id(("zotero-chip-sel", idx))
                        .cursor_pointer()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .on_click(move |_, window, app| {
                            let _ = w_sel.update(app, |view, cx| {
                                flush_active_chip_inputs(view, cx);
                                view.dialog_host.zotero.selected_chip_index = Some(idx);
                                sync_zotero_chip_inputs(view, window, cx);
                                cx.notify();
                            });
                        })
                        .child(short),
                )
                .when(idx > 0, |el| {
                    el.child(
                        Button::new(("zotero-chip-left", idx))
                            .xsmall()
                            .ghost()
                            .icon(lucide_15_icon(IconName::ArrowLeft))
                            .on_click(move |_, window, app| {
                                let _ = w_left.update(app, |view, cx| {
                                    flush_active_chip_inputs(view, cx);
                                    view.dialog_host.zotero.cluster_items.swap(idx, idx - 1);
                                    view.dialog_host.zotero.selected_chip_index = Some(idx - 1);
                                    recompute_view_preview(view);
                                    sync_zotero_chip_inputs(view, window, cx);
                                    cx.notify();
                                });
                            }),
                    )
                })
                .when(idx + 1 < len, |el| {
                    el.child(
                        Button::new(("zotero-chip-right", idx))
                            .xsmall()
                            .ghost()
                            .icon(lucide_15_icon(IconName::ArrowRight))
                            .on_click(move |_, window, app| {
                                let _ = w_right.update(app, |view, cx| {
                                    flush_active_chip_inputs(view, cx);
                                    view.dialog_host.zotero.cluster_items.swap(idx, idx + 1);
                                    view.dialog_host.zotero.selected_chip_index = Some(idx + 1);
                                    recompute_view_preview(view);
                                    sync_zotero_chip_inputs(view, window, cx);
                                    cx.notify();
                                });
                            }),
                    )
                })
                .child(
                    Button::new(("zotero-chip-rm", idx))
                        .xsmall()
                        .ghost()
                        .icon(lucide_15_icon(IconName::Close))
                        .on_click(move |_, window, app| {
                            let _ = w_del.update(app, |view, cx| {
                                flush_active_chip_inputs(view, cx);
                                view.dialog_host.zotero.cluster_items.remove(idx);
                                let next = if view.dialog_host.zotero.cluster_items.is_empty() {
                                    None
                                } else {
                                    Some(idx.min(view.dialog_host.zotero.cluster_items.len() - 1))
                                };
                                view.dialog_host.zotero.selected_chip_index = next;
                                recompute_view_preview(view);
                                sync_zotero_chip_inputs(view, window, cx);
                                cx.notify();
                            });
                        }),
                ),
        );
    }
    row.into_any_element()
}

fn render_chip_inspector(
    ws: &AppWorkspaceView,
    item: &ZoteroCitationItem,
    sel_idx: usize,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let label_opts: Vec<(ZoteroLocatorLabel, String)> = ALL_LOCATOR_LABELS
        .iter()
        .map(|&l| (l, cat.translate(locator_label_key(l))))
        .collect();
    let cur_label = item.label.unwrap_or(ZoteroLocatorLabel::Page);
    let w_lbl = weak.clone();
    let w_sup = weak.clone();
    v_flex()
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(form_row(
            cat.translate("dialogs.zotero.prefix"),
            input_control_full_width(&ws.dialog_host, "zotero.chip.prefix"),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.zotero.locatorLabel"),
            render_dropdown_selector(
                "zotero-locator-dd",
                &label_opts,
                cur_label,
                180.0,
                move |lbl, _, app| {
                    let _ = w_lbl.update(app, |view, cx| {
                        if let Some(target) = view.dialog_host.zotero.cluster_items.get_mut(sel_idx)
                        {
                            target.label = Some(lbl);
                        }
                        recompute_view_preview(view);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.zotero.locator"),
            input_control_full_width(&ws.dialog_host, "zotero.chip.locator"),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.zotero.suffix"),
            input_control_full_width(&ws.dialog_host, "zotero.chip.suffix"),
            cx,
        ))
        .child(render_checkbox_line(
            "zotero-suppress-author",
            cat.translate("dialogs.zotero.suppressAuthor"),
            item.suppress_author,
            move |&checked, _, app| {
                let _ = w_sup.update(app, |view, cx| {
                    if let Some(target) = view.dialog_host.zotero.cluster_items.get_mut(sel_idx) {
                        target.suppress_author = checked;
                    }
                    recompute_view_preview(view);
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

fn commit_zotero_citation_dialog(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    flush_active_chip_inputs(view, cx);
    if view.dialog_host.zotero.cluster_items.is_empty() {
        let cat = rocx_i18n::catalog(view.state.session.locale());
        view.dialog_host.zotero.error_message = Some(cat.translate("dialogs.zotero.emptyCluster"));
        cx.notify();
        return;
    }
    let items_val = serde_json::to_value(&view.dialog_host.zotero.cluster_items).unwrap_or_default();
    let req = if let Some(bid) = view.dialog_host.zotero.editing_begin_fld_char_id {
        CommandId::new("zotero.editCitation").ok().map(|id| {
            CommandRequest::new(id, json!({ "beginFldCharId": bid.0, "items": items_val }))
        })
    } else {
        CommandId::new("zotero.insertCitation")
            .ok()
            .map(|id| CommandRequest::new(id, json!({ "items": items_val })))
    };
    if let Some(cmd) = req {
        match apply_dialog_commands(view, &[cmd], window, cx) {
            Ok(()) => {
                sync_zotero_document_state(view);
                view.dialog_host.zotero.reset_citation_draft();
                close_active_modal(view, window, cx);
            }
            Err(err) => {
                view.dialog_host.zotero.error_message = Some(err);
                cx.notify();
            }
        }
    }
}
