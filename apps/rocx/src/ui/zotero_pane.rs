#![forbid(unsafe_code)]

//! Zotero Library & Document Citations side pane (`ActivePanel::Zotero`).

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement as _, ParentElement as _, Styled as _, WeakEntity,
    div, px,
};
use rocx_contracts::{NodeId, ZoteroCitationItem, ZoteroLocatorLabel};
use rocx_i18n::Catalog;
use serde_json::json;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::shell_dialogs::SettingsTab;
use crate::ui::dialogs::zotero_dialogs::connection_state_label_key;
use crate::ui::side_panes::side_pane_scroll_padding_right_px;
use crate::ui::slot_widgets::lucide_15_icon;
use crate::zotero_bridge::{
    ZoteroPaneTab, ZoteroUiState, trigger_zotero_collections_and_groups_load,
    trigger_zotero_document_refresh, trigger_zotero_search,
};

/// Props passed to [`render_zotero_pane_body`] without creating a circular borrow on `AppWorkspaceView`.
pub struct ZoteroPaneProps<'a> {
    pub zotero: &'a ZoteroUiState,
    pub weak: WeakEntity<AppWorkspaceView>,
}

/// Renders the scrollable body of [`crate::state::ActivePanel::Zotero`].
pub(crate) fn render_zotero_pane_body(
    props: &ZoteroPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let z = props.zotero;
    let weak = props.weak.clone();
    let w_refresh = weak.clone();
    let w_settings = weak.clone();
    let w_tab_lib = weak.clone();
    let w_tab_doc = weak.clone();

    let status_text = z
        .connection_status
        .as_ref()
        .map_or_else(
            || cat.translate("zotero.status.notRunning"),
            |s| cat.translate(connection_state_label_key(s.state)),
        );

    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(status_text),
        )
        .child(
            Button::new("zotero-pane-refresh-btn")
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::RefreshCw))
                .on_click(move |_, _, app| {
                    let _ = w_refresh.update(app, |view, cx| {
                        trigger_zotero_document_refresh(view, false, cx);
                        trigger_zotero_collections_and_groups_load(
                            view,
                            view.dialog_host.zotero.selected_group_id.clone(),
                            cx,
                        );
                    });
                }),
        )
        .child(
            Button::new("zotero-pane-settings-btn")
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::Settings))
                .on_click(move |_, window, app| {
                    let _ = w_settings.update(app, |view, cx| {
                        view.dialog_host.pending_settings_tab = Some(SettingsTab::References);
                        view.state.chrome.active_dialog = ActiveDialog::Settings;
                        view.sync_active_dialog_to_window(window, cx);
                        cx.notify();
                    });
                }),
        );

    let tabs = h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .w_full()
        .child(
            Button::new("zotero-pane-tab-lib")
                .flex_1()
                .xsmall()
                .when(z.pane_tab == ZoteroPaneTab::Library, |b| b.primary())
                .when(z.pane_tab != ZoteroPaneTab::Library, |b| b.ghost())
                .label(cat.translate("zotero.pane.libraryTab"))
                .on_click(move |_, _, app| {
                    let _ = w_tab_lib.update(app, |view, cx| {
                        view.dialog_host.zotero.pane_tab = ZoteroPaneTab::Library;
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("zotero-pane-tab-doc")
                .flex_1()
                .xsmall()
                .when(z.pane_tab == ZoteroPaneTab::Document, |b| b.primary())
                .when(z.pane_tab != ZoteroPaneTab::Document, |b| b.ghost())
                .label(cat.translate("zotero.pane.documentTab"))
                .on_click(move |_, _, app| {
                    let _ = w_tab_doc.update(app, |view, cx| {
                        view.dialog_host.zotero.pane_tab = ZoteroPaneTab::Document;
                        crate::zotero_bridge::sync_zotero_document_state(view);
                        cx.notify();
                    });
                }),
        );

    let list_body = match z.pane_tab {
        ZoteroPaneTab::Library => render_library_list(z, &weak, cat, cx),
        ZoteroPaneTab::Document => render_document_citations_list(z, &weak, cat, cx),
    };

    v_flex()
        .size_full()
        .p_2()
        .gap_2()
        .overflow_hidden()
        .child(header)
        .child(tabs)
        .child(div().flex_1().min_h_0().w_full().child(list_body))
        .into_any_element()
}

fn render_library_list(
    z: &ZoteroUiState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(side_pane_scroll_padding_right_px(2.0)))
        .gap_1();

    if !z.groups.is_empty() {
        let mut group_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1().w_full();
        let w_my = weak.clone();
        group_row = group_row.child(
            Button::new("zotero-pane-my-lib")
                .xsmall()
                .when(z.selected_group_id.is_none(), |b| b.primary())
                .when(z.selected_group_id.is_some(), |b| b.ghost())
                .label(cat.translate("zotero.pane.myLibrary"))
                .on_click(move |_, _, app| {
                    let _ = w_my.update(app, |view, cx| {
                        view.dialog_host.zotero.selected_group_id = None;
                        view.dialog_host.zotero.selected_collection_key = None;
                        let q = view.dialog_host.zotero.search_query.clone();
                        trigger_zotero_collections_and_groups_load(view, None, cx);
                        trigger_zotero_search(view, q, None, None, cx);
                    });
                }),
        );
        for (idx, grp) in z.groups.iter().enumerate() {
            let gid = grp.id.clone();
            let active = z.selected_group_id.as_deref() == Some(grp.id.as_str());
            let w_g = weak.clone();
            group_row = group_row.child(
                Button::new(("zotero-pane-grp", idx))
                    .xsmall()
                    .when(active, |b| b.primary())
                    .when(!active, |b| b.ghost())
                    .label(grp.name.clone())
                    .on_click(move |_, _, app| {
                        let _ = w_g.update(app, |view, cx| {
                            view.dialog_host.zotero.selected_group_id = Some(gid.clone());
                            view.dialog_host.zotero.selected_collection_key = None;
                            let q = view.dialog_host.zotero.search_query.clone();
                            trigger_zotero_collections_and_groups_load(
                                view,
                                Some(gid.clone()),
                                cx,
                            );
                            trigger_zotero_search(view, q, None, Some(gid.clone()), cx);
                        });
                    }),
            );
        }
        list = list.child(group_row);
    }

    if z.search_results.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.zotero.noResults")),
        );
    } else {
        for (idx, item) in z.search_results.iter().enumerate() {
            let cloned = item.clone();
            let w_cite = weak.clone();
            list = list.child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .justify_between()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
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
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(format!("{} {}", item.creators_display, item.year)),
                            ),
                    )
                    .child(
                        Button::new(("zotero-pane-cite-btn", idx))
                            .xsmall()
                            .outline()
                            .label(cat.translate("zotero.pane.cite"))
                            .on_click(move |_, window, app| {
                                let _ = w_cite.update(app, |view, cx| {
                                    view.dialog_host.zotero.reset_citation_draft();
                                    view.dialog_host.zotero.cluster_items.push(
                                        ZoteroCitationItem {
                                            id: json!(1),
                                            uris: vec![cloned.uri.clone()],
                                            item_data: cloned.csl_json.clone(),
                                            label: Some(ZoteroLocatorLabel::Page),
                                            ..ZoteroCitationItem::default()
                                        },
                                    );
                                    view.dialog_host.zotero.selected_chip_index = Some(0);
                                    view.state.chrome.active_dialog = ActiveDialog::ZoteroCitation;
                                    view.sync_active_dialog_to_window(window, cx);
                                    cx.notify();
                                });
                            }),
                    ),
            );
        }
    }

    list.into_any_element()
}

fn render_document_citations_list(
    z: &ZoteroUiState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(side_pane_scroll_padding_right_px(2.0)))
        .gap_1();

    if z.document_citations.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("zotero.pane.noDocCitations")),
        );
    } else {
        for (idx, cit) in z.document_citations.iter().enumerate() {
            let begin_id = NodeId(cit.begin_fld_char_id);
            let items = cit.cluster.citation_items.clone();
            let label = if cit.cluster.plain_citation.is_empty() {
                cit.cluster.citation_id.clone()
            } else {
                cit.cluster.plain_citation.clone()
            };
            let w_edit = weak.clone();
            list = list.child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .justify_between()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.4))
                            .truncate()
                            .child(label),
                    )
                    .child(
                        Button::new(("zotero-pane-edit-btn", idx))
                            .xsmall()
                            .outline()
                            .label(cat.translate("dialogs.manageSources.edit"))
                            .on_click(move |_, window, app| {
                                let _ = w_edit.update(app, |view, cx| {
                                    view.dialog_host.zotero.editing_begin_fld_char_id =
                                        Some(begin_id);
                                    view.dialog_host.zotero.cluster_items = items.clone();
                                    view.dialog_host.zotero.selected_chip_index =
                                        (!items.is_empty()).then_some(0);
                                    view.state.chrome.active_dialog = ActiveDialog::ZoteroCitation;
                                    view.sync_active_dialog_to_window(window, cx);
                                    cx.notify();
                                });
                            }),
                    ),
            );
        }
    }

    list.into_any_element()
}
