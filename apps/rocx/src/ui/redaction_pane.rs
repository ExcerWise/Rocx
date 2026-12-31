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
use rocx_commands::commands::review::{
    first_paragraph_descendant, move_selection_to_part_paragraph, story_scope_for_part_id,
};
use rocx_commands::{DocumentSelection, EditorSession, StyleRedactedParagraph};
use rocx_contracts::{NodeId, PartId, RedactionMark, RedactionTarget};
use rocx_i18n::Catalog;
use rocx_layout::CaretPosition;
use rocx_store::ops::find_element_in_part;
use rocx_store::{NodeKind, OoxmlElement, OoxmlPackage, project_final_paragraph_text};

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::privacy_dialogs::{
    RedactionDialogState, execute_apply_redactions_command, execute_redact_command,
    redaction_exclusions,
};
use crate::ui::dialogs::{
    DialogHost, error_banner, fmt_key, info_banner, input_adjacent_button,
    input_control_full_width, render_checkbox_line, section_heading, sync_input_pair,
};
use crate::ui::side_panes::side_pane_scroll_padding_right_px;
use crate::ui::slot_widgets::lucide_15_icon;

const MAX_SCAN_DEPTH: usize = 256;

/// Target location resolved when clicking a redaction item in the side pane.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RedactionJumpTarget {
    /// Highlighted UTF-16 range inside a paragraph.
    ParagraphRange {
        part_id: PartId,
        paragraph_id: NodeId,
        utf16_start: u32,
        utf16_end: u32,
    },
    /// Whole paragraph (manual block mark, table/container fallback, or style-redacted paragraph).
    Paragraph {
        part_id: PartId,
        paragraph_id: NodeId,
    },
    /// Inline or floating drawing / embedded object with its enclosing paragraph if known.
    Drawing {
        part_id: PartId,
        node_id: NodeId,
        enclosing_paragraph: Option<NodeId>,
    },
    /// Explicit rectangular page-area redaction mark.
    PageRect { page_index: usize, y_pt: f64 },
}

/// Summary entry for a queued redaction mark shown in the side pane.
pub(crate) struct RedactionMarkSummary {
    pub id: u64,
    pub kind_label: String,
    pub detail: String,
    pub jump: Option<RedactionJumpTarget>,
}

fn find_enclosing_paragraph_for_node(
    elem: &OoxmlElement,
    target_id: NodeId,
    current_para: Option<NodeId>,
    depth: usize,
) -> Option<NodeId> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if elem.id == target_id {
        return current_para;
    }
    let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        Some(elem.id)
    } else {
        current_para
    };
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) =
                find_enclosing_paragraph_for_node(ce, target_id, next_para, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Updates session selection for `target` and returns the `(page_index, y_pt)` scroll anchor.
pub(crate) fn apply_redaction_jump_selection(
    session: &mut EditorSession,
    target: &RedactionJumpTarget,
) -> Option<(usize, f64)> {
    match target {
        RedactionJumpTarget::ParagraphRange {
            part_id,
            paragraph_id,
            utf16_start,
            utf16_end,
        } => {
            let story = story_scope_for_part_id(session.package(), part_id)?;
            let max_len = session
                .package()
                .part(part_id)
                .and_then(|part| find_element_in_part(part, *paragraph_id))
                .map(|para| project_final_paragraph_text(para).encode_utf16().count())
                .unwrap_or(0);
            let start = (*utf16_start as usize).min(max_len);
            let end = (*utf16_end as usize).min(max_len).max(start);
            let start_u32 = u32::try_from(start).unwrap_or(0);
            let end_u32 = u32::try_from(end).unwrap_or(start_u32);
            let anchor = CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: *paragraph_id,
                utf16_offset: start_u32,
            };
            let focus = CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: *paragraph_id,
                utf16_offset: end_u32,
            };
            let sel = DocumentSelection::new(story.clone(), anchor.clone(), focus)
                .unwrap_or_else(|_| DocumentSelection::collapsed(story, anchor));
            let _ = session.set_selection(sel);
            AppWorkspaceView::resolve_selection_scroll_target(session).map(|(_, p, y)| (p, y))
        }
        RedactionJumpTarget::Paragraph {
            part_id,
            paragraph_id,
        } => {
            move_selection_to_part_paragraph(session, part_id, *paragraph_id);
            AppWorkspaceView::resolve_selection_scroll_target(session).map(|(_, p, y)| (p, y))
        }
        RedactionJumpTarget::Drawing {
            part_id,
            node_id,
            enclosing_paragraph,
        } => {
            if let Some(pid) = enclosing_paragraph {
                move_selection_to_part_paragraph(session, part_id, *pid);
            }
            let mut sel = session.selection().clone();
            sel.set_selected_drawing(Some(*node_id));
            let _ = session.set_selection(sel);
            AppWorkspaceView::resolve_selection_scroll_target(session).map(|(_, p, y)| (p, y))
        }
        RedactionJumpTarget::PageRect { page_index, y_pt } => {
            let _ = session.ensure_layout();
            if session
                .cached_layout()
                .is_some_and(|layout| *page_index < layout.pages.len())
            {
                Some((*page_index, *y_pt))
            } else {
                None
            }
        }
    }
}

fn jump_to_redaction_target(
    view: &mut AppWorkspaceView,
    target: &RedactionJumpTarget,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let scroll_target = apply_redaction_jump_selection(&mut view.state.session, target);
    view.state.sync_chrome_from_session();
    if let Some((page_index, y_pt)) = scroll_target
        && let Some(layout) = view.state.session.cached_layout().cloned()
    {
        view.scroll_to_page_anchor_y(&layout, page_index, y_pt);
    }
    view.canvas_view
        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
    if crate::ui::is_split_view_rendered(&view.state.session) {
        view.split_canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
    }
    window.refresh();
    cx.notify();
}

/// Props passed to [`render_redaction_pane_body`] without creating a circular borrow on `AppWorkspaceView`.
pub(crate) struct RedactionPaneProps<'a> {
    pub dialog_host: &'a DialogHost,
    pub style_redacted: Vec<StyleRedactedParagraph>,
    pub mark_summaries: Vec<RedactionMarkSummary>,
    pub can_mark_selection: bool,
    pub redaction_area_draw_mode: bool,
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
    sync_input_pair(ws, "redact.search", &search, "", window, cx);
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
                        Some(RedactionJumpTarget::ParagraphRange {
                            part_id: part_id.clone(),
                            paragraph_id: *paragraph_id,
                            utf16_start: *utf16_start,
                            utf16_end: *utf16_end,
                        }),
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
                        NodeKind::Paragraph => Some(RedactionJumpTarget::Paragraph {
                            part_id: part_id.clone(),
                            paragraph_id: *node_id,
                        }),
                        NodeKind::Drawing | NodeKind::EmbeddedObject => {
                            let enclosing_paragraph = pkg.part(part_id).and_then(|p| {
                                find_enclosing_paragraph_for_node(&p.root, *node_id, None, 0)
                            });
                            Some(RedactionJumpTarget::Drawing {
                                part_id: part_id.clone(),
                                node_id: *node_id,
                                enclosing_paragraph,
                            })
                        }
                        _ => pkg
                            .part(part_id)
                            .and_then(|p| find_element_in_part(p, *node_id))
                            .and_then(|el| first_paragraph_descendant(el, 0))
                            .map(|paragraph_id| RedactionJumpTarget::Paragraph {
                                part_id: part_id.clone(),
                                paragraph_id,
                            }),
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
                    Some(RedactionJumpTarget::PageRect {
                        page_index: *page_index,
                        y_pt: *y_pt,
                    }),
                ),
            };
            RedactionMarkSummary {
                id: mark.id,
                kind_label,
                detail,
                jump,
            }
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
            props.redaction_area_draw_mode,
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
        ));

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
    area_draw_mode: bool,
    show_preview: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_area = weak.clone();
    let w_prev = weak;
    let area_btn = Button::new("pane-redact-area-draw")
        .flex_1()
        .min_w_0()
        .small()
        .icon(lucide_15_icon(IconName::SquareDashed))
        .label(cat.translate("ribbon.slots.redactArea"))
        .on_click(move |_, window, app| {
            let _ = w_area.update(app, |view, cx| {
                view.activate_chrome_slot("review.redactArea", None, window, cx);
            });
        });
    let area_btn = if area_draw_mode {
        area_btn.primary()
    } else {
        area_btn.outline()
    };
    v_flex()
        .w_full()
        .gap_1p5()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .gap_1p5()
                .child(
                    Button::new("pane-redact-selection")
                        .flex_1()
                        .min_w_0()
                        .primary()
                        .small()
                        .disabled(!can_mark_selection)
                        .icon(lucide_15_icon(IconName::EyeOff))
                        .label(cat.translate("ribbon.slots.redactSelection"))
                        .on_click(move |_, window, app| {
                            let _ = w_sel.update(app, |view, cx| {
                                view.activate_chrome_slot(
                                    "review.redactSelection",
                                    None,
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .child(area_btn),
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
                    input_adjacent_button("pane-redact-find-mark")
                        .outline()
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

    for summary in &props.mark_summaries {
        let mark_id = summary.id;
        let kind_label = &summary.kind_label;
        let detail = &summary.detail;
        let w_rm = weak.clone();
        let w_jump = weak.clone();
        let jump_clone = summary.jump.clone();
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
                        .on_click(move |_, window, app| {
                            if let Some(target) = jump_clone.clone() {
                                let _ = w_jump.update(app, |view, cx| {
                                    jump_to_redaction_target(view, &target, window, cx);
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
                    .on_click(move |_, window, app| {
                        let target = RedactionJumpTarget::Paragraph {
                            part_id: part_id.clone(),
                            paragraph_id: pid,
                        };
                        let _ = w_jump.update(app, |view, cx| {
                            jump_to_redaction_target(view, &target, window, cx);
                        });
                    }),
            );
        }
        col = col.child(card);
    }
    col.into_any_element()
}

#[cfg(test)]
mod tests;
