#![forbid(unsafe_code)]

//! Modal dialog rendering the PowerToys-style Document Library Batch Rename preview UI.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, WeakEntity, Window, div, px, relative,
};
use rocx_i18n::Catalog;

use crate::document_library::batch_rename::{
    BatchRenameEntry, BatchRenameOptions, BatchRenamePreview, RenameApplyTo, RenameTextFormat,
    compute_batch_rename_preview,
};
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, form_row, input_adjacent_button,
    input_control_full_width, render_checkbox_line, render_dropdown_menu_with_label,
    sync_input_pair,
};

pub(super) const LIBRARY_RENAME_DIALOG_WIDTH_PX: f32 = 760.0;
pub(super) const LIBRARY_RENAME_DIALOG_HEIGHT_PX: f32 = 620.0;
pub(crate) const SEARCH_INPUT_KEY: &str = "librename.search";
pub(crate) const REPLACE_INPUT_KEY: &str = "librename.replace";

/// State backing [`crate::state::ActiveDialog::LibraryBatchRename`].
#[derive(Debug, Clone, Default)]
pub struct LibraryRenameDialogState {
    pub entries: Vec<BatchRenameEntry>,
    pub options: BatchRenameOptions,
    pub broken_refs: BTreeMap<PathBuf, Vec<PathBuf>>,
    pub preview: BatchRenamePreview,
    pub error: Option<String>,
}

impl LibraryRenameDialogState {
    /// Initializes state for `entries` and immediately computes the preview.
    #[must_use]
    pub fn open(
        entries: Vec<BatchRenameEntry>,
        broken_refs: BTreeMap<PathBuf, Vec<PathBuf>>,
    ) -> Self {
        let mut st = Self {
            entries,
            options: BatchRenameOptions::default(),
            broken_refs,
            preview: BatchRenamePreview::default(),
            error: None,
        };
        st.recompute();
        st
    }

    /// Recomputes the instant preview list after any input or option change.
    pub fn recompute(&mut self) {
        self.error = None;
        self.preview =
            compute_batch_rename_preview(&self.entries, &self.options, &self.broken_refs);
    }
}

pub(super) fn sync_library_rename_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let opts = ws.dialog_host.library_rename.options.clone();
    sync_input_pair(ws, SEARCH_INPUT_KEY, &opts.search, "", window, cx);
    sync_input_pair(ws, REPLACE_INPUT_KEY, &opts.replace, "", window, cx);
    Some(SEARCH_INPUT_KEY)
}

fn preview_list_scroll_viewport()
-> impl gpui_kit::ParentElement + gpui_kit::Styled + gpui_kit::IntoElement {
    v_flex()
        .size_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .id("librename-preview-scroll")
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1p5()
}

fn wrap_preview_list_outer_frame(
    list: impl gpui_kit::IntoElement,
    border: gpui_kit::Hsla,
) -> gpui_kit::Div {
    div()
        .w_full()
        .min_w_0()
        .flex_1()
        .min_h(px(0.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(list)
}

pub(super) fn build_library_rename_dialog(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.library_rename;
    let opts = &st.options;

    let search_ctrl = if opts.use_regex {
        let w_help = weak.clone();
        let help_tip = cat.translate("regexHelp.buttonTooltip");
        h_flex()
            .w_full()
            .gap_1()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width(&ws.dialog_host, SEARCH_INPUT_KEY)),
            )
            .child(
                input_adjacent_button("librename-regex-help")
                    .outline()
                    .icon(lucide_15_icon(IconName::CircleQuestionMark))
                    .tooltip(help_tip.clone())
                    .accessibility_label(help_tip)
                    .on_click(move |_, window, app| {
                        let _ = w_help.update(app, |view, view_cx| {
                            view.open_regex_help_window(
                                crate::ui::regex_help::RegexHelpContext::FindReplace,
                                window,
                                view_cx,
                            );
                        });
                    }),
            )
            .into_any_element()
    } else {
        input_control_full_width(&ws.dialog_host, SEARCH_INPUT_KEY)
    };

    let replace_ctrl = v_flex()
        .w_full()
        .gap_0p5()
        .child(input_control_full_width(&ws.dialog_host, REPLACE_INPUT_KEY))
        .child(
            div()
                .text_xs()
                .line_height(relative(1.3))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("documentLibrary.rename.tokenHint")),
        )
        .into_any_element();

    let w_rx = weak.clone();
    let w_all = weak.clone();
    let w_cs = weak.clone();
    let w_enum = weak.clone();
    let flags_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_4()
        .child(render_checkbox_line(
            "librename-use-regex",
            cat.translate("documentLibrary.rename.useRegex"),
            opts.use_regex,
            move |_, _, app| {
                let _ = w_rx.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.use_regex =
                        !view.dialog_host.library_rename.options.use_regex;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "librename-match-all",
            cat.translate("documentLibrary.rename.matchAll"),
            opts.match_all,
            move |_, _, app| {
                let _ = w_all.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.match_all =
                        !view.dialog_host.library_rename.options.match_all;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "librename-case-sensitive",
            cat.translate("documentLibrary.rename.caseSensitive"),
            opts.case_sensitive,
            move |_, _, app| {
                let _ = w_cs.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.case_sensitive =
                        !view.dialog_host.library_rename.options.case_sensitive;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "librename-enumerate",
            cat.translate("documentLibrary.rename.enumerateItems"),
            opts.enumerate_items,
            move |_, _, app| {
                let _ = w_enum.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.enumerate_items =
                        !view.dialog_host.library_rename.options.enumerate_items;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            },
        ));

    let apply_labels: Vec<String> = RenameApplyTo::ALL
        .iter()
        .map(|a| cat.translate(a.label_key()))
        .collect();
    let apply_idx = RenameApplyTo::ALL
        .iter()
        .position(|a| *a == opts.apply_to)
        .unwrap_or(0);
    let w_apply = weak.clone();
    let apply_dd = render_dropdown_menu_with_label(
        "librename-apply-to",
        apply_labels[apply_idx].clone(),
        &apply_labels,
        Some(apply_idx),
        false,
        180.0,
        move |idx, _, app| {
            if let Some(&val) = RenameApplyTo::ALL.get(idx) {
                let _ = w_apply.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.apply_to = val;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            }
        },
        cx,
    );

    let fmt_labels: Vec<String> = RenameTextFormat::ALL
        .iter()
        .map(|f| cat.translate(f.label_key()))
        .collect();
    let fmt_idx = RenameTextFormat::ALL
        .iter()
        .position(|f| *f == opts.formatting)
        .unwrap_or(0);
    let w_fmt = weak.clone();
    let fmt_dd = render_dropdown_menu_with_label(
        "librename-format",
        fmt_labels[fmt_idx].clone(),
        &fmt_labels,
        Some(fmt_idx),
        false,
        190.0,
        move |idx, _, app| {
            if let Some(&val) = RenameTextFormat::ALL.get(idx) {
                let _ = w_fmt.update(app, |view, cx| {
                    view.dialog_host.library_rename.options.formatting = val;
                    view.dialog_host.library_rename.recompute();
                    cx.notify();
                });
            }
        },
        cx,
    );

    let selectors_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_4()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child(cat.translate("documentLibrary.rename.applyTo")),
                )
                .child(apply_dd),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child(cat.translate("documentLibrary.rename.textFormatting")),
                )
                .child(fmt_dd),
        );

    let changed_str = st.preview.changed_count.to_string();
    let total_str = st.preview.rows.len().to_string();
    let summary_text = cat
        .format(
            "documentLibrary.rename.summary",
            &[("changed", &changed_str), ("total", &total_str)],
        )
        .unwrap_or_else(|_| format!("{changed_str} of {total_str} files will be renamed"));

    let mut preview_list = preview_list_scroll_viewport();

    for (idx, row) in st.preview.rows.iter().enumerate() {
        let w_toggle = weak.clone();
        let conflict_label = row.conflict.as_ref().map(|c| cat.translate(c.label_key()));
        let ref_count = row.broken_references.len();
        preview_list = preview_list.child(
            h_flex()
                .flex_row_dir(cx)
                .flex_shrink_0()
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if row.conflict.is_some() {
                    cx.theme().danger
                } else {
                    cx.theme().border
                })
                .when(!row.included, |r| r.opacity(0.55))
                .child(
                    Checkbox::new(SharedString::from(format!("librename-row-{idx}")))
                        .checked(row.included)
                        .on_click(move |_, _, app| {
                            let _ = w_toggle.update(app, |view, cx| {
                                if let Some(item) =
                                    view.dialog_host.library_rename.entries.get_mut(idx)
                                {
                                    item.included = !item.included;
                                    view.dialog_host.library_rename.recompute();
                                    cx.notify();
                                }
                            });
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .truncate()
                        .child(row.original_name.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("→"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .when(row.changed, |d| {
                            d.font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().primary)
                        })
                        .truncate()
                        .child(row.new_name.clone()),
                )
                .when_some(conflict_label, |r, badge| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .rounded_xs()
                            .bg(cx.theme().danger)
                            .text_color(gpui_kit::rgb(0xFFFFFF))
                            .text_xs()
                            .child(badge),
                    )
                })
                .when(row.changed && ref_count > 0, |r| {
                    let count_str = ref_count.to_string();
                    let label = cat
                        .format("documentLibrary.rename.refsBadge", &[("count", &count_str)])
                        .unwrap_or_else(|_| format!("{count_str} refs"));
                    r.child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .rounded_xs()
                            .bg(cx.theme().warning.opacity(0.2))
                            .text_color(cx.theme().warning)
                            .text_xs()
                            .child(label),
                    )
                }),
        );
    }

    let mut body: Vec<AnyElement> = Vec::new();
    let err_msg = st.error.as_deref().or(st.preview.regex_error.as_deref());
    body.extend(error_banner(err_msg, cx));
    body.push(form_row(
        cat.translate("documentLibrary.rename.searchFor"),
        search_ctrl,
        cx,
    ));
    body.push(form_row(
        cat.translate("documentLibrary.rename.replaceWith"),
        replace_ctrl,
        cx,
    ));
    body.push(flags_row.into_any_element());
    body.push(selectors_row.into_any_element());
    body.push(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.35))
            .child(summary_text)
            .into_any_element(),
    );
    body.push(wrap_preview_list_outer_frame(preview_list, cx.theme().border).into_any_element());

    let can_apply = st.preview.can_execute();
    let w_cancel = weak.clone();
    let w_apply_btn = weak.clone();
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("librename-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, win, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        close_active_modal(view, win, cx);
                    });
                }),
        )
        .child(
            Button::new("librename-apply")
                .primary()
                .disabled(!can_apply)
                .label(cat.translate("documentLibrary.rename.applyButton"))
                .on_click(move |_, win, app| {
                    let _ = w_apply_btn.update(app, |view, cx| {
                        view.apply_library_batch_rename(win, cx);
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

#[cfg(test)]
mod tests;
