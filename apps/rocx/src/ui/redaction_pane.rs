#![forbid(unsafe_code)]

//! Redaction & Sanitized PDF Export side panel (`ActivePanel::Redaction`).

use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, WeakEntity, Window, div, px,
};
use rocx_commands::StyleRedactedParagraph;
use rocx_commands::commands::review::{
    first_paragraph_descendant, move_selection_to_part_paragraph,
};
use rocx_contracts::{NodeId, PartId, RedactionMark, RedactionStyle, RedactionTarget};
use rocx_i18n::Catalog;
use rocx_store::ops::find_element_in_part;
use rocx_store::{NodeKind, OoxmlPackage, project_final_paragraph_text};

use crate::measurement::MeasurementSystem;
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::privacy_dialogs::{
    RedactionDialogState, execute_apply_redactions_command, execute_redact_command,
    redaction_exclusions,
};
use crate::ui::dialogs::steppers_previews::{StepperValueKind, wrap_numeric_input_with_scroll};
use crate::ui::dialogs::{
    DialogHost, error_banner, fmt_key, info_banner, input_control_full_width, render_checkbox_line,
    render_radio_selector, section_heading, sync_input_pair,
};
use crate::ui::side_panes::side_pane_scroll_padding_right_px;
use crate::ui::slot_widgets::lucide_15_icon;

/// Summary entry `(mark_id, kind_badge, detail_snippet, optional_jump_target)` for a queued mark.
pub(crate) type RedactionMarkSummary = (u64, String, String, Option<(PartId, NodeId)>);

/// Props passed to [`render_redaction_pane_body`] without creating a circular borrow on `AppWorkspaceView`.
pub(crate) struct RedactionPaneProps<'a> {
    pub dialog_host: &'a DialogHost,
    pub style_redacted: Vec<StyleRedactedParagraph>,
    pub mark_summaries: Vec<RedactionMarkSummary>,
    pub can_mark_selection: bool,
    pub show_preview: bool,
    pub can_apply: bool,
    pub excluded_rects: u64,
    pub excluded_nodes: u64,
    pub weak: WeakEntity<AppWorkspaceView>,
}

/// Initializes the `"redact.*"` text inputs owned by `DialogHost` when opening the Redaction pane.
pub(crate) fn ensure_redaction_pane_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    ws.dialog_host
        .redaction
        .sync_marks_from_session(&ws.state.session);
    ws.dialog_host.redaction.show_preview = ws.state.chrome.show_redaction_preview;
    let search = ws.dialog_host.redaction.search_term.clone();
    let page = ws.dialog_host.redaction.rect_page.clone();
    let x = ws.dialog_host.redaction.rect_x_pt.clone();
    let y = ws.dialog_host.redaction.rect_y_pt.clone();
    let w = ws.dialog_host.redaction.rect_width_pt.clone();
    let h = ws.dialog_host.redaction.rect_height_pt.clone();
    sync_input_pair(ws, "redact.search", &search, "", window, cx);
    sync_input_pair(ws, "redact.rect_page", &page, "1", window, cx);
    sync_input_pair(ws, "redact.rect_x", &x, "72", window, cx);
    sync_input_pair(ws, "redact.rect_y", &y, "72", window, cx);
    sync_input_pair(ws, "redact.rect_w", &w, "180", window, cx);
    sync_input_pair(ws, "redact.rect_h", &h, "24", window, cx);
}

/// Computes localized kind badge, description snippet, and optional jump target for each queued mark.
pub(crate) fn build_mark_summaries(
    pkg: &OoxmlPackage,
    marks: &[RedactionMark],
    cat: &Catalog,
) -> Vec<RedactionMarkSummary> {
    marks
        .iter()
        .map(|mark| {
            let (kind_label, detail, jump) = match &mark.target {
                RedactionTarget::ParagraphRange {
                    part_id,
                    paragraph_id,
                    utf16_start,
                    utf16_end,
                } => {
                    let snippet = pkg
                        .part(part_id)
                        .and_then(|part| find_element_in_part(part, *paragraph_id))
                        .map(|para| {
                            let full = project_final_paragraph_text(para);
                            let units: Vec<u16> = full.encode_utf16().collect();
                            let s = (*utf16_start as usize).min(units.len());
                            let e = (*utf16_end as usize).min(units.len()).max(s);
                            String::from_utf16_lossy(&units[s..e]).trim().to_owned()
                        })
                        .filter(|s| !s.is_empty());
                    let fallback = fmt_key(
                        cat,
                        "dialogs.redaction.markTextSpan",
                        &[
                            ("start", &utf16_start.to_string()),
                            ("end", &utf16_end.to_string()),
                        ],
                    );
                    (
                        cat.translate("dialogs.redaction.markKindParagraph"),
                        snippet.unwrap_or(fallback),
                        Some((part_id.clone(), *paragraph_id)),
                    )
                }
                RedactionTarget::BlockNode { part_id, node_id } => {
                    let kind = pkg
                        .part(part_id)
                        .and_then(|part| find_element_in_part(part, *node_id))
                        .map(|el| el.kind);
                    let kind_label = match kind {
                        Some(NodeKind::Drawing) => cat.translate("dialogs.redaction.markKindImage"),
                        Some(NodeKind::EmbeddedObject) => {
                            cat.translate("dialogs.redaction.markKindEmbeddedObject")
                        }
                        Some(NodeKind::Table) => cat.translate("dialogs.redaction.markKindTable"),
                        Some(NodeKind::TableRow) => {
                            cat.translate("dialogs.redaction.markKindTableRow")
                        }
                        Some(NodeKind::TableCell) => {
                            cat.translate("dialogs.redaction.markKindTableCell")
                        }
                        Some(NodeKind::ContentControl) => {
                            cat.translate("dialogs.redaction.markKindContentControl")
                        }
                        Some(NodeKind::Paragraph) => {
                            cat.translate("dialogs.redaction.markKindParagraph")
                        }
                        _ => fmt_key(
                            cat,
                            "dialogs.redaction.markBlock",
                            &[("id", &node_id.0.to_string())],
                        ),
                    };
                    let detail = mark
                        .label
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            fmt_key(
                                cat,
                                "dialogs.redaction.markBlock",
                                &[("id", &node_id.0.to_string())],
                            )
                        });
                    let jump = kind.and_then(|k| match k {
                        NodeKind::Paragraph => Some((part_id.clone(), *node_id)),
                        _ => pkg
                            .part(part_id)
                            .and_then(|p| find_element_in_part(p, *node_id))
                            .and_then(|el| first_paragraph_descendant(el, 0))
                            .map(|pid| (part_id.clone(), pid)),
                    });
                    (kind_label, detail, jump)
                }
                RedactionTarget::PageRect {
                    page_index,
                    x_pt,
                    y_pt,
                    width_pt,
                    height_pt,
                } => (
                    cat.translate("dialogs.redaction.markPageArea"),
                    format!(
                        "{} {} ({x_pt:.0}, {y_pt:.0} · {width_pt:.0}×{height_pt:.0} pt)",
                        cat.translate("dialogs.redaction.areaPage"),
                        page_index + 1
                    ),
                    None,
                ),
            };
            (mark.id, kind_label, detail, jump)
        })
        .collect()
}

/// Renders the scrollable body of [`crate::state::ActivePanel::Redaction`].
pub(crate) fn render_redaction_pane_body(
    props: &RedactionPaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &props.dialog_host.redaction;
    let weak = props.weak.clone();

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(render_quick_actions(
            props.can_mark_selection,
            props.show_preview,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_find_and_mark(
            props.dialog_host,
            st,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_manual_marks_section(props, weak.clone(), cat, cx))
        .child(render_auto_styles_section(
            &props.style_redacted,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_collapsible_page_area(
            props.dialog_host,
            st,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_export_options(st, weak.clone(), cat, cx));

    if (props.excluded_rects > 0 || props.excluded_nodes > 0)
        && let Some(banner) = info_banner(
            Some(&redaction_exclusions(
                cat,
                props.excluded_rects,
                props.excluded_nodes,
            )),
            cx,
        )
    {
        content = content.child(banner);
    }
    if let Some(warn) = info_banner(
        Some(&cat.translate("dialogs.redaction.warningIrreversible")),
        cx,
    ) {
        content = content.child(warn);
    }
    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        content = content.child(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        content = content.child(err);
    }

    let w_apply = weak.clone();
    let w_export = weak;
    let footer = v_flex()
        .flex_none()
        .w_full()
        .gap_1p5()
        .pt_2()
        .pb_1()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            Button::new("pane-redact-apply-doc")
                .w_full()
                .outline()
                .small()
                .disabled(!props.can_apply)
                .icon(lucide_15_icon(IconName::ShieldAlert))
                .label(cat.translate("dialogs.redaction.applyToDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_apply.update(app, |view, cx| {
                        let cat = rocx_i18n::catalog(view.state.session.locale());
                        execute_apply_redactions_command(view, cat, cx);
                    });
                }),
        )
        .child(
            Button::new("pane-redact-export-pdf")
                .w_full()
                .primary()
                .small()
                .icon(lucide_15_icon(IconName::FileDown))
                .label(cat.translate("dialogs.redaction.applyAndExport"))
                .on_click(move |_, window, app| {
                    let _ = w_export.update(app, |view, cx| {
                        view.open_native_redacted_pdf_dialog(window, cx);
                    });
                }),
        );

    v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .p_2()
        .gap_2()
        .child(
            div()
                .id("redaction-pane-scroll")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_y_scrollbar()
                .pr(px(side_pane_scroll_padding_right_px(8.0)))
                .child(content),
        )
        .child(footer)
        .into_any_element()
}

fn render_quick_actions(
    can_mark_selection: bool,
    show_preview: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    _cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_prev = weak;
    v_flex()
        .w_full()
        .gap_1p5()
        .child(
            Button::new("pane-redact-selection")
                .w_full()
                .primary()
                .small()
                .disabled(!can_mark_selection)
                .icon(lucide_15_icon(IconName::EyeOff))
                .label(cat.translate("ribbon.slots.redactSelection"))
                .on_click(move |_, window, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        view.activate_chrome_slot("review.redactSelection", None, window, cx);
                    });
                }),
        )
        .child(render_checkbox_line(
            "pane-redact-preview",
            cat.translate("ribbon.slots.redactPreview"),
            show_preview,
            move |next, _, app| {
                let _ = w_prev.update(app, |view, cx| {
                    view.state.chrome.show_redaction_preview = *next;
                    view.dialog_host.redaction.show_preview = *next;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

fn render_find_and_mark(
    host: &DialogHost,
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_find = weak.clone();
    let w_case = weak.clone();
    let w_word = weak;
    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(cat.translate("findReplace.findWhat"), cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(input_control_full_width(host, "redact.search")),
                )
                .child(
                    Button::new("pane-redact-find-mark")
                        .outline()
                        .small()
                        .icon(lucide_15_icon(IconName::Search))
                        .label(cat.translate("findReplace.findTab"))
                        .on_click(move |_, _, app| {
                            let _ = w_find.update(app, |view, cx| {
                                let cat = rocx_i18n::catalog(view.state.session.locale());
                                let cmd =
                                    view.dialog_host.redaction.build_find_and_mark_command(cat);
                                view.state.chrome.show_redaction_preview = true;
                                view.dialog_host.redaction.show_preview = true;
                                execute_redact_command(view, cmd, None, cx);
                            });
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_2()
                .child(render_checkbox_line(
                    "pane-redact-case",
                    cat.translate("navigation.find.matchCase"),
                    st.match_case,
                    move |next, _, app| {
                        let _ = w_case.update(app, |view, cx| {
                            view.dialog_host.redaction.match_case = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(render_checkbox_line(
                    "pane-redact-word",
                    cat.translate("navigation.find.wholeWord"),
                    st.whole_word,
                    move |next, _, app| {
                        let _ = w_word.update(app, |view, cx| {
                            view.dialog_host.redaction.whole_word = *next;
                            cx.notify();
                        });
                    },
                )),
        )
        .into_any_element()
}

fn render_manual_marks_section(
    props: &RedactionPaneProps<'_>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_str = props.mark_summaries.len().to_string();
    let heading = fmt_key(
        cat,
        "dialogs.redaction.marksCount",
        &[("count", &count_str)],
    );
    let w_clear = weak.clone();
    let mut col = v_flex().w_full().gap_1().child(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_1()
            .child(section_heading(heading, cx))
            .child(
                Button::new("pane-redact-clear")
                    .ghost()
                    .xsmall()
                    .disabled(props.mark_summaries.is_empty())
                    .label(cat.translate("dialogs.redaction.clearAll"))
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            let cmd = view.dialog_host.redaction.build_clear_marks_command();
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
            ),
    );

    if props.mark_summaries.is_empty() {
        return col
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.redaction.empty")),
            )
            .into_any_element();
    }

    for (mark_id, kind_label, detail, jump_target) in &props.mark_summaries {
        let mark_id = *mark_id;
        let w_rm = weak.clone();
        let w_jump = weak.clone();
        let jump_clone = jump_target.clone();
        let row_btn_id: SharedString = format!("pane-redact-jump-{mark_id}").into();
        let rm_btn_id: SharedString = format!("pane-redact-rm-{mark_id}").into();
        let label = format!("{kind_label} · {detail}");
        let jump_tip = cat.translate("dialogs.redaction.jumpToMark");

        col = col.child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .justify_between()
                .gap_1()
                .px_1p5()
                .py_1()
                .rounded_sm()
                .bg(cx.theme().secondary.opacity(0.35))
                .child(
                    Button::new(row_btn_id)
                        .ghost()
                        .xsmall()
                        .flex_1()
                        .min_w_0()
                        .disabled(jump_clone.is_none())
                        .tooltip(jump_tip)
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .truncate()
                                .child(label),
                        )
                        .on_click(move |_, _, app| {
                            if let Some((part_id, para_id)) = jump_clone.clone() {
                                let _ = w_jump.update(app, |view, cx| {
                                    move_selection_to_part_paragraph(
                                        &mut view.state.session,
                                        &part_id,
                                        para_id,
                                    );
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    Button::new(rm_btn_id)
                        .ghost()
                        .xsmall()
                        .icon(lucide_15_icon(IconName::Trash))
                        .tooltip(cat.translate("dialogs.redaction.removeMark"))
                        .on_click(move |_, _, app| {
                            let _ = w_rm.update(app, |view, cx| {
                                let cmd = view
                                    .dialog_host
                                    .redaction
                                    .build_remove_mark_command(mark_id);
                                execute_redact_command(view, cmd, None, cx);
                            });
                        }),
                ),
        );
    }
    col.into_any_element()
}

fn render_auto_styles_section(
    entries: &[StyleRedactedParagraph],
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut col = v_flex().w_full().gap_1().child(section_heading(
        cat.translate("dialogs.redaction.autoStylesHeading"),
        cx,
    ));

    if entries.is_empty() {
        return col
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.redaction.autoStylesEmpty")),
            )
            .into_any_element();
    }

    let mut grouped: BTreeMap<&str, (&str, Vec<&StyleRedactedParagraph>)> = BTreeMap::new();
    for entry in entries {
        grouped
            .entry(entry.style_id.as_str())
            .or_insert_with(|| (entry.style_name.as_str(), Vec::new()))
            .1
            .push(entry);
    }

    for (style_id, (style_name, paras)) in grouped {
        let style_id_owned = style_id.to_owned();
        let w_edit = weak.clone();
        let count_str = paras.len().to_string();
        let count_label = fmt_key(
            cat,
            "dialogs.redaction.autoStyleCount",
            &[("count", &count_str)],
        );
        let edit_btn_id: SharedString = format!("pane-redact-edit-style-{style_id}").into();
        let mut card = v_flex()
            .w_full()
            .gap_1()
            .p_1p5()
            .rounded_sm()
            .bg(cx.theme().secondary.opacity(0.28))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(format!("{style_name} · {count_label}")),
                    )
                    .child(
                        Button::new(edit_btn_id)
                            .ghost()
                            .xsmall()
                            .label(cat.translate("dialogs.redaction.editStyle"))
                            .on_click(move |_, window, app| {
                                let sid = style_id_owned.clone();
                                let _ = w_edit.update(app, |view, cx| {
                                    view.pending_dialog_style_id = Some(sid);
                                    view.open_dialog_for_kind(
                                        ActiveDialog::ModifyStyle,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
            );
        for para in paras.iter().take(5) {
            let pid = para.paragraph_id;
            let part_id = para.part_id.clone();
            let w_jump = weak.clone();
            let btn_id: SharedString = format!("pane-redact-auto-jump-{}", pid.0).into();
            let text = if para.snippet.is_empty() {
                fmt_key(
                    cat,
                    "dialogs.redaction.markBlock",
                    &[("id", &pid.0.to_string())],
                )
            } else {
                para.snippet.clone()
            };
            card = card.child(
                Button::new(btn_id)
                    .ghost()
                    .xsmall()
                    .w_full()
                    .tooltip(cat.translate("dialogs.redaction.jumpToMark"))
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(text),
                    )
                    .on_click(move |_, _, app| {
                        let part = part_id.clone();
                        let _ = w_jump.update(app, |view, cx| {
                            move_selection_to_part_paragraph(&mut view.state.session, &part, pid);
                            cx.notify();
                        });
                    }),
            );
        }
        col = col.child(card);
    }
    col.into_any_element()
}

fn render_collapsible_page_area(
    host: &DialogHost,
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_toggle = weak.clone();
    let chevron = if st.area_expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let mut col = v_flex().w_full().gap_1p5().child(
        Button::new("pane-redact-area-toggle")
            .ghost()
            .xsmall()
            .w_full()
            .justify_start()
            .icon(lucide_15_icon(chevron))
            .label(cat.translate("dialogs.redaction.markPageArea"))
            .on_click(move |_, _, app| {
                let _ = w_toggle.update(app, |view, cx| {
                    view.dialog_host.redaction.area_expanded =
                        !view.dialog_host.redaction.area_expanded;
                    cx.notify();
                });
            }),
    );
    if !st.area_expanded {
        return col.into_any_element();
    }
    let page_kind = StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 100_000,
    };
    let pos_kind = StepperValueKind::Scalar {
        step: 1.0,
        min: 0.0,
        max: 5000.0,
    };
    let size_kind = StepperValueKind::Scalar {
        step: 1.0,
        min: 1.0,
        max: 5000.0,
    };
    let w_add = weak.clone();
    let field = |label: String, key: &'static str, kind: StepperValueKind| {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(wrap_numeric_input_with_scroll(
                weak.clone(),
                host,
                key,
                Some(52.0),
                kind,
                MeasurementSystem::Metric,
            ))
    };
    col = col
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(field(
                    cat.translate("dialogs.redaction.areaPage"),
                    "redact.rect_page",
                    page_kind,
                ))
                .child(field(
                    cat.translate("dialogs.redaction.areaX"),
                    "redact.rect_x",
                    pos_kind,
                ))
                .child(field(
                    cat.translate("dialogs.redaction.areaY"),
                    "redact.rect_y",
                    pos_kind,
                ))
                .child(field(
                    cat.translate("dialogs.redaction.areaWidth"),
                    "redact.rect_w",
                    size_kind,
                ))
                .child(field(
                    cat.translate("dialogs.redaction.areaHeight"),
                    "redact.rect_h",
                    size_kind,
                )),
        )
        .child(
            Button::new("pane-redact-add-rect")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::SquarePlus))
                .label(cat.translate("dialogs.redaction.markPageAreaAction"))
                .on_click(move |_, _, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let cat = rocx_i18n::catalog(view.state.session.locale());
                        let cmd = view.dialog_host.redaction.build_add_rect_command(cat);
                        view.state.chrome.show_redaction_preview = true;
                        view.dialog_host.redaction.show_preview = true;
                        execute_redact_command(view, cmd, None, cx);
                    });
                }),
        );
    col.into_any_element()
}

fn render_export_options(
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_style = weak.clone();
    let w_dpi = weak.clone();
    let w_strip = weak;
    let style_options = [
        (
            RedactionStyle::Black,
            cat.translate("dialogs.redaction.styleBlack"),
        ),
        (
            RedactionStyle::White,
            cat.translate("dialogs.redaction.styleWhite"),
        ),
    ];
    let dpi_options = [
        (72u16, "72 DPI".to_owned()),
        (150u16, "150 DPI".to_owned()),
        (300u16, "300 DPI".to_owned()),
    ];
    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.redaction.style"),
            cx,
        ))
        .child(render_radio_selector(
            "pane-redact-style-radio",
            &style_options,
            st.style,
            true,
            move |style, _, app| {
                let _ = w_style.update(app, |view, cx| {
                    view.dialog_host.redaction.style = style;
                    cx.notify();
                });
            },
            cx,
        ))
        .child(section_heading(cat.translate("dialogs.redaction.dpi"), cx))
        .child(render_radio_selector(
            "pane-redact-dpi-radio",
            &dpi_options,
            st.dpi,
            true,
            move |dpi_val, _, app| {
                let _ = w_dpi.update(app, |view, cx| {
                    view.dialog_host.redaction.dpi = dpi_val;
                    cx.notify();
                });
            },
            cx,
        ))
        .child(render_checkbox_line(
            "pane-redact-strip-meta",
            cat.translate("dialogs.redaction.stripMetadata"),
            st.strip_all_metadata,
            move |next, _, app| {
                let _ = w_strip.update(app, |view, cx| {
                    view.dialog_host.redaction.strip_all_metadata = *next;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}
