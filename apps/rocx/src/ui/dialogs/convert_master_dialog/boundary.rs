use super::*;

pub(super) fn build_right_preview_pane(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_boundaries = weak.clone();
    let w_all = weak.clone();
    let w_goto = weak.clone();

    let mode_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    option_pill(
                        "cm-mode-boundaries",
                        cat.translate("dialogs.convertMaster.splitBoundaries"),
                        st.view_mode == PreviewViewMode::SplitBoundaries,
                        cx,
                    )
                    .on_click(move |_, _, app| {
                        let _ = w_boundaries.update(app, |view, cx| {
                            view.dialog_host.convert_master.view_mode =
                                PreviewViewMode::SplitBoundaries;
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    option_pill(
                        "cm-mode-all-pages",
                        cat.translate("dialogs.convertMaster.allPages"),
                        st.view_mode == PreviewViewMode::AllPages,
                        cx,
                    )
                    .on_click(move |_, _, app| {
                        let _ = w_all.update(app, |view, cx| {
                            view.dialog_host.convert_master.view_mode = PreviewViewMode::AllPages;
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(input_control(host, "convert_master.go_to_page", 58.0))
                .child(
                    Button::new("cm-go-to-page-btn")
                        .small()
                        .outline()
                        .label(cat.translate("dialogs.convertMaster.goToPage"))
                        .on_click(move |_, _, app| {
                            let _ = w_goto.update(app, |view, cx| {
                                jump_convert_master_to_page(view, cx);
                            });
                        }),
                ),
        );

    let boundary_strip = build_boundary_comparison_strip(st, cat, cx);
    let preview_body = match st.view_mode {
        PreviewViewMode::AllPages => build_virtualized_page_grid(st, weak, cat, cx),
        PreviewViewMode::SplitBoundaries => build_virtualized_boundary_list(st, weak, cat, cx),
    };

    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h(px(0.0))
        .gap_2()
        .child(mode_bar)
        .child(boundary_strip)
        .child(preview_body)
        .into_any_element()
}

pub(in super::super) fn jump_convert_master_to_page(
    view: &mut AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = &mut view.dialog_host.convert_master;
    let raw = st.go_to_page_text.trim();
    let Ok(one_based) = raw.parse::<usize>() else {
        return;
    };
    let page_idx = one_based
        .saturating_sub(1)
        .min(st.page_count.saturating_sub(1));
    let row_idx = page_idx / GRID_COLUMNS;
    st.view_mode = PreviewViewMode::AllPages;
    st.grid_scroll_handle
        .scroll_to_item(row_idx, ScrollStrategy::Top);
    if let Some(split_idx) = st.split_index_for_page(page_idx) {
        st.selected_split_index = Some(split_idx);
    }
    view.schedule_convert_master_thumbnails(cx);
    cx.notify();
}

pub(super) fn build_boundary_comparison_strip(
    st: &ConvertToMasterDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let title = div()
        .text_xs()
        .line_height(relative(1.35))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(cat.translate("dialogs.convertMaster.previewBoundaryTitle"));

    let content = if let Some(sel_idx) = st.selected_split_index
        && let Some(split) = st.splits.get(sel_idx)
    {
        let start_page_1 = (split.page_index + 1).min(st.page_count);
        let prev_card = if split.page_index > 0 {
            let prev_page_idx = split.page_index - 1;
            let prev_name = if sel_idx > 0 {
                st.splits[sel_idx - 1].heading_title.clone()
            } else {
                cat.translate("dialogs.convertMaster.frontMatterRow")
            };
            let label = fmt_key(
                cat,
                "dialogs.convertMaster.prevDocEnd",
                &[
                    ("name", &prev_name),
                    ("page", &(prev_page_idx + 1).to_string()),
                ],
            );
            render_boundary_thumb_card(
                label,
                prev_page_idx,
                st.thumbnails.peek(prev_page_idx),
                st.layout.is_some(),
                cx,
            )
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h(px(94.0))
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .bg(cx.theme().muted.opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child("—")
                .into_any_element()
        };

        let next_label = fmt_key(
            cat,
            "dialogs.convertMaster.nextDocStart",
            &[
                ("name", &split.heading_title),
                ("page", &start_page_1.to_string()),
            ],
        );
        let next_card = render_boundary_thumb_card(
            next_label,
            split.page_index,
            st.thumbnails.peek(split.page_index),
            st.layout.is_some(),
            cx,
        );

        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(prev_card)
            .child(
                v_flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .child(lucide_15_icon(IconName::SquareSplitHorizontal)),
            )
            .child(next_card)
            .into_any_element()
    } else {
        div()
            .h(px(80.0))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.convertMaster.errorNoSplits"))
            .into_any_element()
    };

    v_flex()
        .w_full()
        .flex_shrink_0()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.45))
        .child(title)
        .child(content)
        .into_any_element()
}

pub(super) fn render_boundary_thumb_card(
    label: String,
    page_index: usize,
    image: Option<Arc<RenderImage>>,
    has_layout: bool,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .h(px(94.0))
        .p_1p5()
        .gap_2()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(render_thumbnail_box(
            page_index, image, has_layout, 60.0, 78.0, cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .into_any_element()
}

pub(super) fn build_virtualized_page_grid(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let page_count = st.page_count;
    let row_count = page_count.div_ceil(GRID_COLUMNS);
    let has_layout = st.layout.is_some();
    let page_infos = st.page_infos.clone();
    let splits = st.splits.clone();
    let thumbs = st.thumbnails.clone();
    let visible_cell = Rc::clone(&st.visible_grid_rows);
    let scroll_handle = st.grid_scroll_handle.clone();
    let page_badge_tpl = cat.translate("dialogs.convertMaster.pageBadge");
    let split_badge_lbl = cat.translate("dialogs.convertMaster.splitBadge");
    let cont_hint = cat.translate("dialogs.convertMaster.continuationPageHint");
    let border_color = cx.theme().border;
    let accent_color = cx.theme().accent;
    let bg_color = cx.theme().background;
    let muted_color = cx.theme().muted;
    let fg_color = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let is_converting = st.is_converting;
    let w_list = weak.clone();

    div()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .overflow_hidden()
        .child(
            uniform_list("cm-page-grid", row_count, move |range, _window, cx| {
                *visible_cell.borrow_mut() = Some(range.clone());
                let mut needs_thumbs = false;
                let items = range
                    .map(|row_idx| {
                        let mut row = h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .h(px(GRID_ROW_HEIGHT_PX))
                            .pb_2()
                            .gap_2();
                        for col in 0..GRID_COLUMNS {
                            let page_idx = row_idx * GRID_COLUMNS + col;
                            if page_idx >= page_count {
                                row = row.child(div().flex_1().min_w_0());
                                continue;
                            }
                            if has_layout && !thumbs.is_known_or_in_flight(page_idx) {
                                needs_thumbs = true;
                            }
                            let info = page_infos.get(page_idx);
                            let is_cont = has_layout
                                && info.is_some_and(|i| {
                                    i.is_continuation_only || i.first_new_block_idx.is_none()
                                });
                            let is_split = splits.iter().any(|s| s.page_index == page_idx);
                            let can_toggle = has_layout && !is_cont && !is_converting;
                            let page_lbl =
                                page_badge_tpl.replace("{page}", &(page_idx + 1).to_string());
                            let w_click = w_list.clone();

                            let mut tile = v_flex()
                                .id(("cm-page-tile", page_idx))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .p_1p5()
                                .gap_1()
                                .items_center()
                                .rounded_sm()
                                .border_1()
                                .border_color(if is_split { accent_color } else { border_color })
                                .bg(if is_split {
                                    accent_color.opacity(0.10)
                                } else if is_cont {
                                    muted_color.opacity(0.6)
                                } else {
                                    bg_color
                                })
                                .when(is_cont, |el| {
                                    let tip = cont_hint.clone();
                                    el.opacity(0.55).tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                })
                                .when(can_toggle, |el| {
                                    el.cursor_pointer().on_click(move |_, _, app| {
                                        let _ = w_click.update(app, |view, cx| {
                                            let cat = catalog(view.state.session.locale());
                                            let _ = view
                                                .dialog_host
                                                .convert_master
                                                .toggle_split_at_page(page_idx, cat);
                                            view.schedule_convert_master_thumbnails(cx);
                                            cx.notify();
                                        });
                                    })
                                })
                                .child(render_thumbnail_box(
                                    page_idx,
                                    thumbs.peek(page_idx),
                                    has_layout,
                                    86.0,
                                    112.0,
                                    cx,
                                ))
                                .child(
                                    h_flex()
                                        .flex_row_dir(cx)
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(relative(1.35))
                                                .text_color(if is_cont {
                                                    muted_fg
                                                } else {
                                                    fg_color
                                                })
                                                .child(page_lbl),
                                        )
                                        .when(is_split, |el| {
                                            el.child(
                                                div()
                                                    .px_1()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(accent_color)
                                                    .text_xs()
                                                    .line_height(relative(1.25))
                                                    .text_color(cx.theme().accent_foreground)
                                                    .child(split_badge_lbl.clone()),
                                            )
                                        }),
                                );
                            if !has_layout {
                                tile = tile.opacity(0.8);
                            }
                            row = row.child(tile);
                        }
                        row.into_any_element()
                    })
                    .collect::<Vec<_>>();
                if needs_thumbs {
                    let w_sched = w_list.clone();
                    cx.defer(move |app| {
                        let _ = w_sched.update(app, |view, view_cx| {
                            view.schedule_convert_master_thumbnails(view_cx);
                        });
                    });
                }
                items
            })
            .size_full()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .track_scroll(&scroll_handle),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll_handle)
                    .id("cm-grid-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

pub(super) fn build_virtualized_boundary_list(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let splits = st.splits.clone();
    let selected_idx = st.selected_split_index;
    let has_layout = st.layout.is_some();
    let thumbs = st.thumbnails.clone();
    let visible_cell = Rc::clone(&st.visible_boundary_rows);
    let scroll_handle = st.boundary_scroll_handle.clone();
    let page_badge_tpl = cat.translate("dialogs.convertMaster.pageBadge");
    let border_color = cx.theme().border;
    let accent_color = cx.theme().accent;
    let bg_color = cx.theme().background;
    let fg_color = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let w_list = weak.clone();

    div()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .overflow_hidden()
        .child(
            uniform_list(
                "cm-boundary-list",
                splits.len(),
                move |range, _window, cx| {
                    *visible_cell.borrow_mut() = Some(range.clone());
                    let mut needs_thumbs = false;
                    let items = range
                        .map(|idx| {
                            let split = &splits[idx];
                            if has_layout
                                && (!thumbs.is_known_or_in_flight(split.page_index)
                                    || (split.page_index > 0
                                        && !thumbs.is_known_or_in_flight(split.page_index - 1)))
                            {
                                needs_thumbs = true;
                            }
                            let is_sel = selected_idx == Some(idx);
                            let page_lbl = page_badge_tpl
                                .replace("{page}", &(split.page_index + 1).to_string());
                            let w_row = w_list.clone();

                            div()
                                .w_full()
                                .h(px(BOUNDARY_ROW_HEIGHT_PX))
                                .pb_1p5()
                                .child(
                                    h_flex()
                                        .id(("cm-boundary-item", idx))
                                        .flex_row_dir(cx)
                                        .size_full()
                                        .px_2()
                                        .py_1()
                                        .gap_2()
                                        .items_center()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(if is_sel {
                                            accent_color
                                        } else {
                                            border_color
                                        })
                                        .bg(if is_sel {
                                            accent_color.opacity(0.12)
                                        } else {
                                            bg_color
                                        })
                                        .on_click(move |_, _, app| {
                                            let _ = w_row.update(app, |view, cx| {
                                                view.dialog_host
                                                    .convert_master
                                                    .selected_split_index = Some(idx);
                                                view.schedule_convert_master_thumbnails(cx);
                                                cx.notify();
                                            });
                                        })
                                        .child(render_thumbnail_box(
                                            split.page_index,
                                            thumbs.peek(split.page_index),
                                            has_layout,
                                            40.0,
                                            52.0,
                                            cx,
                                        ))
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .gap_0p5()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .line_height(relative(1.35))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(fg_color)
                                                        .truncate()
                                                        .child(split.heading_title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .line_height(relative(1.35))
                                                        .text_color(muted_fg)
                                                        .child(page_lbl),
                                                ),
                                        ),
                                )
                                .into_any_element()
                        })
                        .collect::<Vec<_>>();
                    if needs_thumbs {
                        let w_sched = w_list.clone();
                        cx.defer(move |app| {
                            let _ = w_sched.update(app, |view, view_cx| {
                                view.schedule_convert_master_thumbnails(view_cx);
                            });
                        });
                    }
                    items
                },
            )
            .size_full()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .track_scroll(&scroll_handle),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll_handle)
                    .id("cm-boundary-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

pub(super) fn render_thumbnail_box(
    page_index: usize,
    image: Option<Arc<RenderImage>>,
    has_layout: bool,
    w_px: f32,
    h_px: f32,
    cx: &App,
) -> AnyElement {
    let base = div()
        .w(px(w_px))
        .h(px(h_px))
        .flex_shrink_0()
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden();

    if let Some(img) = image {
        base.child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        Corners::default(),
                        Arc::clone(&img),
                        0,
                        false,
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
    } else {
        base.bg(cx.theme().muted)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(relative(1.35))
            .text_color(cx.theme().muted_foreground)
            .child(if has_layout {
                format!("{}", page_index + 1)
            } else {
                format!("P.{}", page_index + 1)
            })
            .into_any_element()
    }
}
