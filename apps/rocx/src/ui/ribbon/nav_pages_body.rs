use super::*;

pub(super) fn render_nav_headings_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(nav_scroll_content_padding_right_px(8.0)))
        .gap_1();
    if props.nav_outline.headings.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("navigation.headings.noHeadings")),
            )
            .into_any_element();
    }

    for (idx, item) in props.nav_outline.headings.iter().enumerate() {
        let indent_px = px(f32::from(item.level.saturating_sub(1)) * 10.0);
        let cb = Rc::clone(&props.on_jump_heading);
        let para_id = item.target_paragraph_id;
        let (word_badge, stats_tip) = format_heading_stats(item, cat);
        let tip = SharedString::from(stats_tip);
        list = list.child(
            div()
                .id(SharedString::from(format!("nav-heading-{idx}")))
                .px_2()
                .py_1()
                .ps(indent_px + px(8.0), cx)
                .rounded_sm()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| cb(para_id, window, cx))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_row_dir(cx)
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .px_1()
                                        .rounded_sm()
                                        .bg(props.tokens.ribbon_group_bg)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(word_badge),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(item.page_number.clone()),
                                ),
                        ),
                ),
        );
    }
    list.into_any_element()
}

/// Returns how many thumbnail columns fit inside `viewport_width_px`, clamped to at least `1`.
#[must_use]
pub(crate) fn thumbnail_columns_for_width(viewport_width_px: f32) -> usize {
    if !viewport_width_px.is_finite() || viewport_width_px <= 0.0 {
        return 1;
    }
    let usable = nav_scroll_content_width_px(viewport_width_px) - 2.0 * THUMBNAIL_VIEWPORT_PAD_X_PX;
    if usable <= THUMBNAIL_TILE_WIDTH_PX {
        return 1;
    }
    let pitch = THUMBNAIL_TILE_WIDTH_PX + THUMBNAIL_COL_GAP_PX;
    ((usable + THUMBNAIL_COL_GAP_PX) / pitch).floor().max(1.0) as usize
}

/// Returns the total horizontal width in logical pixels occupied by `columns` tiles and gaps.
#[must_use]
pub(crate) fn thumbnail_grid_width_px(
    columns: usize,
    tile_width_px: f32,
    column_gap_px: f32,
) -> f32 {
    let cols = columns.max(1);
    (cols as f32) * tile_width_px.max(1.0)
        + (cols.saturating_sub(1) as f32) * column_gap_px.max(0.0)
}

/// Computes `(top_spacer_px, bottom_spacer_px)` for row-virtualized multi-column thumbnails.
#[must_use]
pub(crate) fn virtual_thumbnail_grid_spacers(
    total_pages: usize,
    visible_range: &Range<usize>,
    row_stride_px: f32,
    columns: usize,
) -> (f32, f32) {
    if total_pages == 0 || !row_stride_px.is_finite() || row_stride_px <= 0.0 {
        return (0.0, 0.0);
    }
    let cols = columns.max(1);
    let total_rows = total_pages.div_ceil(cols);
    let start = visible_range.start.min(total_pages);
    let end = visible_range.end.clamp(start, total_pages);
    let start_row = start / cols;
    let end_row = if start == end {
        start_row
    } else {
        end.div_ceil(cols).min(total_rows)
    };
    let top_px = (start_row as f32) * row_stride_px;
    let bottom_px = (total_rows.saturating_sub(end_row) as f32) * row_stride_px;
    (top_px, bottom_px)
}

pub(super) fn render_thumbnail_preview(
    thumb: &PageThumbnailItem,
    border_color: gpui_kit::Hsla,
    muted_color: gpui_kit::Hsla,
) -> AnyElement {
    let card_w = px(thumb.width_px as f32);
    let card_h = px(thumb.height_px as f32);
    if let Some(img) = thumb.image.clone() {
        div()
            .w(card_w)
            .h(card_h)
            .border_1()
            .border_color(border_color)
            .bg(gpui_kit::rgb(0xFFFFFF))
            .child(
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
        div()
            .w(card_w)
            .h(card_h)
            .border_1()
            .border_color(border_color)
            .bg(gpui_kit::rgb(0xFFFFFF))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(muted_color)
                    .child(thumb.display_label.clone()),
            )
            .into_any_element()
    }
}

pub(super) fn render_nav_pages_body(props: &SidePaneProps<'_>, cx: &App) -> AnyElement {
    let vp = &props.thumbnails;
    let cols = vp.columns.max(1);
    let tile_w_px = vp.tile_width_px.max(1.0);
    let col_gap_px = vp.column_gap_px.max(0.0);
    let row_gap_px = vp.row_gap_px.max(0.0);
    let row_stride_px = vp.item_height_px + row_gap_px;
    let grid_width_px = thumbnail_grid_width_px(cols, tile_w_px, col_gap_px);
    let (top_spacer_px, bottom_spacer_px) =
        virtual_thumbnail_grid_spacers(vp.total_pages, &vp.visible_range, row_stride_px, cols);

    let mut list = v_flex()
        .id("nav-pages-scroll-viewport")
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(vp.scroll_handle)
        .px(px(THUMBNAIL_VIEWPORT_PAD_X_PX))
        .items_center();

    if top_spacer_px > 0.0 {
        list = list.child(div().flex_none().w_full().h(px(top_spacer_px)));
    }

    let muted_color = cx.theme().muted_foreground;
    let first_row_index = vp.visible_range.start.min(vp.total_pages) / cols;
    for (row_offset, row_thumbs) in vp.items.chunks(cols).enumerate() {
        let row_index = first_row_index + row_offset;
        let mut row = h_flex()
            .id(SharedString::from(format!("nav-page-row-{row_index}")))
            .flex_none()
            .w(px(grid_width_px))
            .h(px(row_stride_px))
            .flex_row_dir(cx)
            .items_center()
            .justify_start()
            .gap(px(col_gap_px));

        for thumb in row_thumbs {
            let cb = Rc::clone(&props.on_jump_page);
            let page_idx = thumb.page_index;
            let preview = render_thumbnail_preview(thumb, props.tokens.ribbon_border, muted_color);

            row = row.child(
                div()
                    .id(SharedString::from(format!("nav-page-thumb-{page_idx}")))
                    .flex_none()
                    .w(px(tile_w_px))
                    .h(px(vp.item_height_px))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(THUMBNAIL_TILE_PAD_PX))
                    .rounded_sm()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| cb(page_idx, window, cx))
                    .child(
                        v_flex()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(preview),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .child(thumb.display_label.clone()),
                            ),
                    ),
            );
        }

        list = list.child(row);
    }

    if bottom_spacer_px > 0.0 {
        list = list.child(div().flex_none().w_full().h(px(bottom_spacer_px)));
    }

    h_flex()
        .flex_row_dir(cx)
        .items_stretch()
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(list)
        .child(
            div()
                .flex_none()
                .w(Scrollbar::width())
                .h_full()
                .relative()
                .child(
                    Scrollbar::new(vp.scroll_handle)
                        .id("nav-pages-scrollbar")
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
        )
        .into_any_element()
}

pub(super) fn render_nav_find_options_row(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_prev = Rc::clone(&props.on_find_prev);
    let on_next = Rc::clone(&props.on_find_next);
    let on_case = Rc::clone(&props.on_toggle_match_case);
    let on_word = Rc::clone(&props.on_toggle_whole_word);
    let on_comments = Rc::clone(&props.on_toggle_find_search_comments);
    let total = props.find_matches.len();

    h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("find-match-case")
                        .label("Aa")
                        .xsmall()
                        .selected(props.find_match_case)
                        .when(props.find_match_case, |b| b.primary())
                        .when(!props.find_match_case, |b| b.outline())
                        .tooltip(cat.translate("navigation.find.matchCase"))
                        .on_click(move |_, window, cx| on_case(window, cx)),
                )
                .child(
                    Button::new("find-whole-word")
                        .label("W")
                        .xsmall()
                        .selected(props.find_whole_word)
                        .when(props.find_whole_word, |b| b.primary())
                        .when(!props.find_whole_word, |b| b.outline())
                        .tooltip(cat.translate("navigation.find.wholeWord"))
                        .on_click(move |_, window, cx| on_word(window, cx)),
                )
                .when(
                    props
                        .state
                        .chrome
                        .feature_visibility
                        .is_enabled(FeatureGroup::Reviewing),
                    |row| {
                        row.child(
                            Button::new("find-search-comments")
                                .icon(lucide_15_icon(IconName::MessagesSquare))
                                .xsmall()
                                .selected(props.find_search_comments)
                                .when(props.find_search_comments, |b| b.primary())
                                .when(!props.find_search_comments, |b| b.outline())
                                .tooltip(cat.translate("navigation.find.searchComments"))
                                .on_click(move |_, window, cx| on_comments(window, cx)),
                        )
                    },
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .items_center()
                .child(
                    Button::new("find-prev-btn")
                        .icon(lucide_15_icon(IconName::ChevronUp))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(total == 0)
                        .tooltip(cat.translate("navigation.find.previousAriaLabel"))
                        .on_click(move |_, window, cx| on_prev(window, cx)),
                )
                .child(
                    Button::new("find-next-btn")
                        .icon(lucide_15_icon(IconName::ChevronDown))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(total == 0)
                        .tooltip(cat.translate("navigation.find.nextAriaLabel"))
                        .on_click(move |_, window, cx| on_next(window, cx)),
                ),
        )
        .into_any_element()
}

pub(super) fn render_nav_find_mode_strip(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let modes = [
        (
            "find-mode-lit",
            FindMatchMode::Literal,
            "navigation.find.modeLiteral",
            "findReplace.matchModeLiteral",
        ),
        (
            "find-mode-re",
            FindMatchMode::Regex,
            "navigation.find.modeRegex",
            "findReplace.matchModeRegex",
        ),
        (
            "find-mode-wc",
            FindMatchMode::Wildcard,
            "navigation.find.modeWildcard",
            "findReplace.matchModeWildcard",
        ),
    ];
    let mut strip = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1();
    for (id, mode, label_key, tip_key) in modes {
        let on_mode = Rc::clone(&props.on_select_find_match_mode);
        let active = props.find_match_mode == mode;
        strip = strip.child(
            Button::new(id)
                .icon(lucide_15_icon(find_match_mode_icon(mode)))
                .label(cat.translate(label_key))
                .xsmall()
                .selected(active)
                .when(active, |b| b.primary())
                .when(!active, |b| b.outline())
                .tooltip(cat.translate(tip_key))
                .on_click(move |_, window, cx| on_mode(mode, window, cx)),
        );
    }
    let on_regex_help = Rc::clone(&props.on_open_regex_help);
    let help_tip = cat.translate("regexHelp.buttonTooltip");
    strip = strip.child(
        Button::new("find-mode-regex-help")
            .outline()
            .xsmall()
            .compact()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(help_tip.clone())
            .accessibility_label(help_tip)
            .on_click(move |_, window, cx| on_regex_help(window, cx)),
    );
    strip.into_any_element()
}

pub(super) fn render_nav_find_result_row(
    idx: usize,
    hit: &FindMatch,
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb = Rc::clone(&props.on_jump_find_match);
    let active = idx == props.active_find_index;
    let mut card = v_flex()
        .id(SharedString::from(format!("nav-find-hit-{idx}")))
        .w_full()
        .min_w_0()
        .px_2()
        .py_1()
        .gap_0p5()
        .rounded_sm()
        .border_1()
        .border_color(if active {
            props.tokens.active_chip_border
        } else {
            props.tokens.ribbon_border
        })
        .bg(if active {
            props.tokens.active_chip_bg
        } else {
            props.tokens.ribbon_group_bg
        })
        .cursor_pointer()
        .on_click(move |_, window, cx| cb(idx, window, cx));

    if hit.comment_id.is_some() {
        let author = hit.comment_author.as_deref().map(str::trim).unwrap_or("");
        let badge_text = if author.is_empty() {
            cat.translate("common.comment")
        } else {
            cat.format("navigation.find.commentByAuthor", &[("author", author)])
                .unwrap_or_else(|_| author.to_owned())
        };
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(lucide_15_icon(IconName::MessagesSquare).text_color(cx.theme().primary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().primary)
                        .truncate()
                        .child(badge_text),
                ),
        );
    }
    card.child(
        div()
            .min_w_0()
            .text_xs()
            .truncate()
            .child(hit.paragraph_text.clone()),
    )
    .into_any_element()
}

pub(super) fn render_nav_find_input_row(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let entries = &props.state.settings.recent_find_queries;
    let current = props.find_input.read(cx).text().to_string();
    let recent_tip = cat.translate("dialogs.insertSymbol.recentHeading");
    let trigger = Button::new("nav-find-history-dd")
        .outline()
        .small()
        .compact()
        .flex_shrink_0()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .tooltip(recent_tip.clone())
        .accessibility_label(recent_tip);

    let dropdown = if entries.is_empty() {
        trigger.disabled(true).into_any_element()
    } else {
        let items = entries.clone();
        let on_select = Rc::clone(&props.on_select_find_history);
        // `Popover::render` already maps `Anchor` through `logical_anchor`, so passing
        // `Anchor::TopRight` expands inward into the pane in both LTR and RTL.
        trigger
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
                let max_h = crate::ui::dialogs::dropdown_scroll_max_height(items.len());
                let right_pad = crate::ui::dialogs::dropdown_item_right_padding(items.len());
                if let Some(cap) = max_h {
                    menu = menu.scrollable(true).max_h(px(cap));
                }
                for entry in items.iter().cloned() {
                    let cb = Rc::clone(&on_select);
                    let checked = current == entry;
                    let next_val = entry.clone();
                    let item = if right_pad > 0.0 {
                        let text = entry;
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr(px(right_pad))
                                .line_height(gpui_kit::relative(1.35))
                                .child(text.clone())
                        })
                    } else {
                        PopupMenuItem::new(entry)
                    };
                    menu = menu.item(item.checked(checked).on_click(move |_, window, app| {
                        cb(next_val.clone(), window, app);
                    }));
                }
                menu
            })
            .into_any_element()
    };

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(props.find_input).small()),
        )
        .child(dropdown)
        .into_any_element()
}

pub(super) fn render_nav_find_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let total = props.find_matches.len();
    let counter_text = if props.find_error.is_some() {
        String::new()
    } else if props.find_input.read(cx).text().to_string().is_empty() {
        cat.translate("navigation.find.idle")
    } else if total == 0 {
        cat.translate("navigation.find.noResults")
    } else {
        let cur = (props.active_find_index + 1).min(total).to_string();
        let tot = total.to_string();
        cat.format(
            "navigation.find.counter",
            &[("current", cur.as_str()), ("total", tot.as_str())],
        )
        .unwrap_or_else(|_| format!("{cur}/{tot}"))
    };

    let mut results = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .pr(px(nav_scroll_content_padding_right_px(0.0)))
        .gap_1();
    for (idx, hit) in props.find_matches.iter().enumerate() {
        results = results.child(render_nav_find_result_row(idx, hit, props, cat, cx));
    }

    let mut root = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .p_2()
        .gap_2()
        .child(render_nav_find_input_row(props, cat, cx))
        .child(render_nav_find_options_row(props, cat, cx))
        .child(render_nav_find_mode_strip(props, cat, cx));
    if let Some(err) = props.find_error {
        root = root.child(
            div()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().danger)
                .bg(cx.theme().danger.opacity(0.12))
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(err.to_owned()),
        );
    }
    root.child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(counter_text),
    )
    .child(results)
    .into_any_element()
}

pub(super) fn spotlight_rgb_hex(style_id: &str) -> u32 {
    let c = style_spotlight_color(style_id);
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

pub(super) fn render_style_spotlight_header(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spotlight_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.styleSpotlight",
    );
    let dispatch = Rc::clone(&props.on_slot);
    let tip = if spotlight_slot.enabled || spotlight_slot.disabled_reason.is_empty() {
        cat.translate("view.styleSpotlight")
    } else {
        spotlight_slot.disabled_reason.clone()
    };
    let mut toggle = Button::new("styles-pane-spotlight-btn")
        .icon(lucide_15_icon(IconName::Palette))
        .label(cat.translate("view.styleSpotlight"))
        .xsmall()
        .disabled(!spotlight_slot.enabled)
        .tooltip(tip)
        .on_click(move |_, window, cx| dispatch("view.styleSpotlight", None, window, cx));
    toggle = if spotlight_slot.active {
        toggle.primary()
    } else {
        toggle.ghost()
    };

    let mut chips = h_flex().flex_row_dir(cx).items_center().gap_1();
    for (idx, st) in props.styles.iter().take(6).enumerate() {
        let swatch = gpui_kit::rgb(spotlight_rgb_hex(&st.style_id));
        let label = SharedString::from(st.display_name.clone());
        chips = chips.child(
            div()
                .id(SharedString::from(format!("spotlight-legend-{idx}")))
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .bg(swatch)
                .border_1()
                .border_color(props.tokens.ribbon_border)
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
        );
    }

    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_2()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_header_bg)
        .child(toggle)
        .child(chips)
        .into_any_element()
}

/// Returns all curated OOXML section page-layout presets for the Styles pane Page Layouts tab.
#[must_use]
pub fn section_page_layout_presets() -> &'static [SectionPagePresetInfo] {
    SECTION_PAGE_PRESETS
}

pub(super) fn filter_matches_style_kind(filter: StylesPaneFilter, kind: StyleKind) -> bool {
    match filter {
        StylesPaneFilter::All => true,
        StylesPaneFilter::Paragraph => kind == StyleKind::Paragraph,
        StylesPaneFilter::Character => kind == StyleKind::Character,
        StylesPaneFilter::Table => kind == StyleKind::Table,
        StylesPaneFilter::List => kind == StyleKind::Numbering,
        StylesPaneFilter::PageLayouts => false,
    }
}

pub(super) fn quick_pick_from_def(
    def: &StyleDefinition,
    cascade: Option<&StyleCascade>,
) -> StyleQuickPick {
    let display_name = if def.name.trim().is_empty() {
        def.style_id.clone()
    } else {
        def.name.clone()
    };
    let (font_family, font_size_pt, bold, italic, color_rgb) = if let Some(c) = cascade {
        let base_run = c.doc_defaults_run_style();
        let resolved = match def.kind {
            StyleKind::Paragraph => Some(
                c.resolve_paragraph(Some(&def.style_id), None, None)
                    .default_run_style,
            ),
            StyleKind::Character => Some(c.resolve_run(&base_run, Some(&def.style_id), None)),
            StyleKind::Table | StyleKind::Numbering => None,
        };
        if let Some(r) = resolved {
            let color_rgb = r
                .color
                .map(|col| (u32::from(col.r) << 16) | (u32::from(col.g) << 8) | u32::from(col.b));
            (
                r.font_family.as_deref().map(str::to_owned),
                r.font_size_pt,
                r.is_bold(),
                r.is_italic(),
                color_rgb,
            )
        } else {
            (None, 11.0, false, false, None)
        }
    } else {
        let bold = def.r_pr.iter().any(|p| {
            p.local_name == "b"
                && p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        });
        let italic = def.r_pr.iter().any(|p| {
            p.local_name == "i"
                && p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        });
        (None, 11.0, bold, italic, None)
    };
    let is_heading = def.p_pr.iter().any(|p| p.local_name == "outlineLvl")
        || def.style_id.starts_with("Heading")
        || display_name.starts_with("Heading");
    StyleQuickPick {
        style_id: def.style_id.clone(),
        display_name,
        font_family,
        font_size_pt,
        bold,
        italic,
        color_rgb,
        is_heading,
        ui_priority: def.ui_priority.unwrap_or(999),
    }
}

pub(super) fn visit_style_hierarchy_dfs(
    idx: usize,
    depth: usize,
    items: &[StylesPaneRow],
    children: &BTreeMap<usize, Vec<usize>>,
    visited: &mut BTreeSet<usize>,
    out: &mut Vec<StylesPaneRow>,
) {
    if !visited.insert(idx) {
        return;
    }
    let mut row = items[idx].clone();
    row.depth = depth.min(8);
    out.push(row);
    if let Some(kids) = children.get(&idx) {
        for &kid in kids {
            visit_style_hierarchy_dfs(kid, depth + 1, items, children, visited, out);
        }
    }
}
