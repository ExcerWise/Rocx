use super::*;

pub(super) fn read_mode_nav_cluster(
    props: &ReadModeBarProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let safe_total = props.total_pages.max(1);
    let safe_current = props.current_page.clamp(1, safe_total);
    let cur_str = safe_current.to_string();
    let tot_str = safe_total.to_string();
    let page_label = cat
        .format(
            "viewer.pageIndicator",
            &[("current", cur_str.as_str()), ("total", tot_str.as_str())],
        )
        .unwrap_or_else(|_| format!("{safe_current} / {safe_total}"));
    let is_book = props.state.session.page_spread_mode() == PageSpreadMode::BookView;

    let on_prev = Rc::clone(&props.on_prev_page);
    let on_next = Rc::clone(&props.on_next_page);
    let on_single = Rc::clone(&props.on_slot);
    let on_book = Rc::clone(&props.on_slot);

    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .items_center()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .px_1()
                .child(cat.translate("view.readMode")),
        )
        .child(
            Button::new("read-mode-prev-page-btn")
                .icon(lucide_15_icon(IconName::ChevronLeft))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current <= 1)
                .tooltip(cat.translate("readMode.previousPage"))
                .on_click(move |_, window, cx| on_prev(window, cx)),
        )
        .child(
            div()
                .id("read-mode-page-indicator")
                .px_1p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(page_label),
        )
        .child(
            Button::new("read-mode-next-page-btn")
                .icon(lucide_15_icon(IconName::ChevronRight))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current >= safe_total)
                .tooltip(cat.translate("readMode.nextPage"))
                .on_click(move |_, window, cx| on_next(window, cx)),
        )
        .child(
            div()
                .w(px(1.0))
                .h(px(16.0))
                .mx_1()
                .bg(props.tokens.ribbon_border),
        )
        .child(
            Button::new("read-mode-single-page-btn")
                .icon(lucide_15_icon(IconName::File))
                .label(cat.translate("view.singlePage"))
                .xsmall()
                .compact()
                .selected(!is_book)
                .when(!is_book, |b| b.primary())
                .when(is_book, |b| b.ghost())
                .tooltip(cat.translate("view.singlePage"))
                .on_click(move |_, window, cx| on_single("view.singlePage", None, window, cx)),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::LargeDocuments),
            |row| {
                row.child(
                    Button::new("read-mode-book-view-btn")
                        .icon(lucide_15_icon(IconName::BookOpenText))
                        .label(cat.translate("view.bookView"))
                        .xsmall()
                        .compact()
                        .selected(is_book)
                        .when(is_book, |b| b.primary())
                        .when(!is_book, |b| b.ghost())
                        .tooltip(cat.translate("view.bookView"))
                        .on_click(move |_, window, cx| on_book("view.bookView", None, window, cx)),
                )
            },
        )
        .into_any_element()
}

pub(super) fn read_mode_action_cluster(
    props: &ReadModeBarProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let zoom_pct = (props.state.session.zoom() * 100.0)
        .round()
        .clamp(20.0, 600.0) as u32;
    let zoom_label = format!("{zoom_pct}%");
    let on_zout = Rc::clone(&props.on_slot);
    let on_zin = Rc::clone(&props.on_slot);
    let on_find = Rc::clone(&props.on_slot);
    let on_edit = Rc::clone(&props.on_edit_document);

    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .items_center()
        .child(
            Button::new("read-mode-zoom-out-btn")
                .icon(lucide_15_icon(IconName::ZoomOut))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomOut"))
                .on_click(move |_, window, cx| on_zout("view.zoom_out", None, window, cx)),
        )
        .child(
            div()
                .id("read-mode-zoom-label")
                .px_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(zoom_label),
        )
        .child(
            Button::new("read-mode-zoom-in-btn")
                .icon(lucide_15_icon(IconName::ZoomIn))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomIn"))
                .on_click(move |_, window, cx| on_zin("view.zoom_in", None, window, cx)),
        )
        .child(
            div()
                .w(px(1.0))
                .h(px(16.0))
                .mx_1()
                .bg(props.tokens.ribbon_border),
        )
        .child(
            Button::new("read-mode-find-btn")
                .icon(lucide_15_icon(IconName::Search))
                .label(cat.translate("desktop.find"))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("desktop.find"))
                .on_click(move |_, window, cx| on_find("edit.find", None, window, cx)),
        )
        .child(
            Button::new("read-mode-edit-doc-btn")
                .icon(lucide_15_icon(IconName::Pencil))
                .label(cat.translate("readMode.editDocument"))
                .xsmall()
                .primary()
                .tooltip(cat.translate("readMode.editDocument"))
                .on_click(move |_, window, cx| on_edit(window, cx)),
        )
        .into_any_element()
}

/// Renders the slim Read / Viewer Mode top bar replacing editing Ribbon/Classic toolbars.
#[must_use]
pub fn render_read_mode_top_bar(props: &ReadModeBarProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    h_flex()
        .id("read-mode-top-bar")
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_1p5()
        .gap_2()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .aria_label(cat.translate("readMode.toolbarLabel"))
        .child(read_mode_nav_cluster(props, cat, cx))
        .child(read_mode_action_cluster(props, cat, cx))
        .into_any_element()
}

/// Renders the unobtrusive top-right floating `Exit Full Screen` pill (`Esc` / `Ctrl+Shift+J`).
#[must_use]
pub fn render_full_screen_exit_pill(
    locale: Locale,
    on_slot: SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = cat.translate("view.exitFullScreen");
    let shortcut_hint = if cfg!(target_os = "macos") {
        "Esc / Cmd+Shift+J"
    } else {
        "Esc / Ctrl+Shift+J"
    };
    div()
        .id("full-screen-exit-pill")
        .absolute()
        .top_3()
        .right_4()
        .rounded_full()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .shadow_md()
        .px_2()
        .py_1()
        .child(
            Button::new("full-screen-exit-btn")
                .icon(lucide_15_icon(IconName::Minimize2))
                .label(label.clone())
                .xsmall()
                .ghost()
                .tooltip(format!("{label} ({shortcut_hint})"))
                .on_click(move |_, window, cx| {
                    on_slot(
                        "view.fullScreen",
                        Some(serde_json::json!(false)),
                        window,
                        cx,
                    );
                }),
        )
        .into_any_element()
}

/// Returns the declarative compact layout spec for `group_id`, if one is defined.
#[must_use]
pub fn ribbon_group_layout_spec(group_id: &str) -> Option<&'static [RibbonItemSpec]> {
    Some(match group_id {
        "home.history" => HOME_HISTORY_LAYOUT,
        "home.clipboard" => HOME_CLIPBOARD_LAYOUT,
        "home.font" => HOME_FONT_LAYOUT,
        "home.paragraph" => HOME_PARAGRAPH_LAYOUT,
        "home.styles" => HOME_STYLES_LAYOUT,
        "home.editing" => HOME_EDITING_LAYOUT,
        "insert.pages" => INSERT_PAGES_LAYOUT,
        "insert.tables" => INSERT_TABLES_LAYOUT,
        "insert.illustrations" => INSERT_ILLUSTRATIONS_LAYOUT,
        "insert.links" => INSERT_LINKS_LAYOUT,
        "insert.headerFooter" => INSERT_HEADER_FOOTER_LAYOUT,
        "insert.symbols" => INSERT_SYMBOLS_LAYOUT,
        "insert.forms" => INSERT_FORMS_LAYOUT,
        "insert.objects" => INSERT_OBJECTS_LAYOUT,
        "design.documentFormatting" => DESIGN_FORMATTING_LAYOUT,
        "design.pageBackground" => DESIGN_BACKGROUND_LAYOUT,
        "layout.pageSetup" => LAYOUT_PAGE_SETUP_LAYOUT,
        "layout.paragraph" => LAYOUT_PARAGRAPH_LAYOUT,
        "references.toc" => REFERENCES_TOC_LAYOUT,
        "references.footnotes" => REFERENCES_FOOTNOTES_LAYOUT,
        "references.captions" => REFERENCES_CAPTIONS_LAYOUT,
        "references.citations" => REFERENCES_CITATIONS_LAYOUT,
        "references.zotero" => REFERENCES_ZOTERO_LAYOUT,
        "references.index" => REFERENCES_INDEX_LAYOUT,
        "references.master" => REFERENCES_MASTER_LAYOUT,
        "review.comments" => REVIEW_COMMENTS_LAYOUT,
        "review.tracking" => REVIEW_TRACKING_LAYOUT,
        "review.redaction" => REVIEW_REDACTION_LAYOUT,
        "review.changes" => REVIEW_CHANGES_LAYOUT,
        "review.compare" => REVIEW_COMPARE_LAYOUT,
        "review.history" => REVIEW_HISTORY_LAYOUT,
        "tools.proofing" => TOOLS_PROOFING_LAYOUT,
        "tools.utilities" => TOOLS_UTILITIES_LAYOUT,
        "tools.master" => TOOLS_MASTER_LAYOUT,
        "tools.settings" => TOOLS_SETTINGS_LAYOUT,
        "view.views" => VIEW_VIEWS_LAYOUT,
        "view.show" => VIEW_SHOW_LAYOUT,
        "view.appearance" => VIEW_APPEARANCE_LAYOUT,
        "view.zoom" => VIEW_ZOOM_LAYOUT,
        "view.window" => VIEW_WINDOW_LAYOUT,
        "table.rowsColumns" => TABLE_ROWS_COLUMNS_LAYOUT,
        "table.merge" => TABLE_MERGE_LAYOUT,
        "table.style" => TABLE_STYLE_LAYOUT,
        "table.data" => TABLE_DATA_LAYOUT,
        "picture.adjust" => PICTURE_ADJUST_LAYOUT,
        "picture.arrange" => PICTURE_ARRANGE_LAYOUT,
        "picture.size" => PICTURE_SIZE_LAYOUT,
        "headerFooter.insert" => HF_INSERT_LAYOUT,
        "headerFooter.navigation" => HF_NAVIGATION_LAYOUT,
        "headerFooter.options" => HF_OPTIONS_LAYOUT,
        "headerFooter.position" => HF_POSITION_LAYOUT,
        "headerFooter.close" => HF_CLOSE_LAYOUT,
        "equation.tools" => EQUATION_TOOLS_LAYOUT,
        "equation.symbols" => EQUATION_SYMBOLS_LAYOUT,
        "shape.insert" => SHAPE_INSERT_LAYOUT,
        "shape.style" => SHAPE_STYLE_LAYOUT,
        "shape.textBox" => SHAPE_TEXT_BOX_LAYOUT,
        "shape.arrange" => SHAPE_ARRANGE_LAYOUT,
        "shape.size" => SHAPE_SIZE_LAYOUT,
        _ => return None,
    })
}

/// Computes `(any_enabled, any_active)` across all slot entries in a grouped ribbon dropdown.
#[must_use]
pub(crate) fn grouped_dropdown_state(
    entries: &[RibbonMenuEntry],
    slots: &[ProjectedSlot],
) -> (bool, bool) {
    let mut any_enabled = false;
    let mut any_active = false;
    for entry in entries {
        if let RibbonMenuEntry::Slot(sid) = entry
            && let Some(slot) = slots.iter().find(|s| s.descriptor.id == *sid)
        {
            any_enabled |= slot.state.enabled;
            any_active |= slot.state.active;
        }
    }
    (any_enabled, any_active)
}

/// Returns `(top_count, bottom_count)` splitting `count` items into two balanced rows.
#[must_use]
pub(crate) const fn split_slots_into_two_rows(count: usize) -> (usize, usize) {
    if count < 2 {
        (count, 0)
    } else {
        (count.div_ceil(2), count / 2)
    }
}

/// Returns the direction-aware dialog launcher icon for ribbon group footers.
#[must_use]
pub(crate) const fn ribbon_launcher_icon(rtl: bool) -> IconName {
    if rtl {
        IconName::SquareArrowOutDownLeft
    } else {
        IconName::SquareArrowOutDownRight
    }
}

pub(super) fn wrap_slot_with_keytip(
    el: AnyElement,
    slot_id: &str,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> AnyElement {
    if let Some((tab_id, buf)) = tab_keytips
        && let Some(code) = ribbon_slot_keytip(tab_id, slot_id)
        && code.starts_with(buf)
    {
        wrap_with_keytip_badge(el, code, buf, cx)
    } else {
        el
    }
}

pub(super) fn collect_spec_referenced_slots(
    spec: &[RibbonItemSpec],
    out: &mut BTreeSet<&'static str>,
) {
    for item in spec {
        match item {
            RibbonItemSpec::Slot(sid) => {
                out.insert(*sid);
            }
            RibbonItemSpec::Dropdown { items, .. }
            | RibbonItemSpec::CompactDropdown { items, .. } => {
                for entry in *items {
                    if let RibbonMenuEntry::Slot(sid) = entry {
                        out.insert(*sid);
                    }
                }
            }
            RibbonItemSpec::TwoRows { top, bottom } => {
                collect_spec_referenced_slots(top, out);
                collect_spec_referenced_slots(bottom, out);
            }
        }
    }
}

pub(super) fn render_ribbon_grouped_dropdown(
    spec: RibbonGroupedDropdownSpec<'_>,
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> Option<AnyElement> {
    let cat = catalog(ctx.locale);
    let label = cat.translate(spec.label_key);
    let (any_enabled, any_active) = grouped_dropdown_state(spec.entries, &group.slots);
    let tooltip_text = spec
        .primary_slot
        .and_then(|pid| group.slots.iter().find(|s| s.descriptor.id == pid))
        .map(slot_tooltip_text)
        .unwrap_or_else(|| label.clone());

    let mut menu_items: Vec<GroupedDropdownMenuItem> = Vec::with_capacity(spec.entries.len());
    for entry in spec.entries {
        match entry {
            RibbonMenuEntry::Separator => {
                if !menu_items.is_empty()
                    && !matches!(menu_items.last(), Some(GroupedDropdownMenuItem::Separator))
                {
                    menu_items.push(GroupedDropdownMenuItem::Separator);
                }
            }
            RibbonMenuEntry::Slot(sid) => {
                if let Some(slot) = group.slots.iter().find(|s| s.descriptor.id == *sid) {
                    let item_label = if crate::chrome_router::slot_opens_dialog_in_menu(sid) {
                        crate::chrome_router::ensure_menu_ellipsis(slot.label.clone())
                    } else {
                        slot.label.clone()
                    };
                    menu_items.push(GroupedDropdownMenuItem::Action {
                        label: item_label,
                        icon: slot_icon(sid),
                        slot_id: sid,
                        checked: slot.state.active,
                        enabled: slot.state.enabled,
                    });
                }
            }
        }
    }
    while matches!(menu_items.last(), Some(GroupedDropdownMenuItem::Separator)) {
        menu_items.pop();
    }
    if !menu_items
        .iter()
        .any(|m| matches!(m, GroupedDropdownMenuItem::Action { .. }))
    {
        return None;
    }

    let content = if spec.compact_row {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1()
            .child(lucide_15_icon(spec.icon).size(px(14.0)))
            .child(div().text_xs().child(label))
            .child(lucide_15_icon(IconName::ChevronDown).size(px(10.0)))
            .into_any_element()
    } else {
        v_flex()
            .items_center()
            .justify_center()
            .gap_0p5()
            .child(lucide_15_icon(spec.icon).size(px(18.0)))
            .child(div().text_size(px(11.0)).child(label))
            .child(lucide_15_icon(IconName::ChevronDown).size(px(10.0)))
            .into_any_element()
    };

    let btn = Button::new(SharedString::from(format!(
        "{}-grp-dd-{}",
        ctx.id_prefix, spec.id
    )))
    .small()
    .disabled(!any_enabled)
    .selected(any_active)
    .tooltip(tooltip_text)
    .when(spec.compact_row, |b| {
        b.h(px(RIBBON_ICON_BUTTON_PX)).px_1p5()
    })
    .when(!spec.compact_row, |b| {
        b.h(px(RIBBON_TALL_BUTTON_PX)).px_1p5().py_0p5()
    })
    .when(any_active, |b| b.primary())
    .when(!any_active, |b| b.ghost())
    .child(content);

    let rendered = if any_enabled {
        let dispatch = Rc::clone(&ctx.on_slot);
        btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for item in &menu_items {
                match item {
                    GroupedDropdownMenuItem::Separator => menu = menu.separator(),
                    GroupedDropdownMenuItem::Action {
                        label: item_label,
                        icon: item_icon,
                        slot_id,
                        checked,
                        enabled,
                    } => {
                        let d = Rc::clone(&dispatch);
                        let sid = *slot_id;
                        let param = default_param_for_slot(sid);
                        menu = menu.item(
                            PopupMenuItem::new(item_label.clone())
                                .icon(lucide_15_icon(*item_icon))
                                .checked(*checked)
                                .disabled(!*enabled)
                                .on_click(move |_, window, app| {
                                    d(sid, param.clone(), window, app);
                                }),
                        );
                    }
                }
            }
            menu
        })
        .into_any_element()
    } else {
        btn.into_any_element()
    };
    if let Some((tab_id, buf)) = tab_keytips {
        let matching_code = spec
            .primary_slot
            .and_then(|pid| ribbon_slot_keytip(tab_id, pid))
            .filter(|code| code.starts_with(buf))
            .or_else(|| {
                spec.entries.iter().find_map(|entry| {
                    let RibbonMenuEntry::Slot(sid) = entry else {
                        return None;
                    };
                    ribbon_slot_keytip(tab_id, sid).filter(|code| code.starts_with(buf))
                })
            });
        if let Some(code) = matching_code {
            return Some(wrap_with_keytip_badge(rendered, code, buf, cx));
        }
    }
    Some(rendered)
}

pub(super) fn render_ribbon_item_spec(
    spec: &RibbonItemSpec,
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> Option<AnyElement> {
    match spec {
        RibbonItemSpec::Slot(sid) => {
            let slot = group.slots.iter().find(|s| s.descriptor.id == *sid)?;
            let slot_el = render_projected_slot(slot, ctx, cx);
            Some(wrap_slot_with_keytip(
                slot_el,
                slot.descriptor.id,
                tab_keytips,
                cx,
            ))
        }
        RibbonItemSpec::Dropdown {
            id,
            label_key,
            icon,
            primary_slot,
            items,
        } => render_ribbon_grouped_dropdown(
            RibbonGroupedDropdownSpec {
                id,
                label_key,
                icon: *icon,
                primary_slot: *primary_slot,
                entries: items,
                compact_row: false,
            },
            group,
            ctx,
            tab_keytips,
            cx,
        ),
        RibbonItemSpec::CompactDropdown {
            id,
            label_key,
            icon,
            primary_slot,
            items,
        } => render_ribbon_grouped_dropdown(
            RibbonGroupedDropdownSpec {
                id,
                label_key,
                icon: *icon,
                primary_slot: *primary_slot,
                entries: items,
                compact_row: true,
            },
            group,
            ctx,
            tab_keytips,
            cx,
        ),
        RibbonItemSpec::TwoRows { top, bottom } => {
            let top_items: Vec<AnyElement> = top
                .iter()
                .filter_map(|item| render_ribbon_item_spec(item, group, ctx, tab_keytips, cx))
                .collect();
            let bottom_items: Vec<AnyElement> = bottom
                .iter()
                .filter_map(|item| render_ribbon_item_spec(item, group, ctx, tab_keytips, cx))
                .collect();
            if top_items.is_empty() && bottom_items.is_empty() {
                return None;
            }
            let col = v_flex()
                .gap_0p5()
                .items_start()
                .when(!top_items.is_empty(), |c| {
                    c.child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(top_items),
                    )
                })
                .when(!bottom_items.is_empty(), |c| {
                    c.child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(bottom_items),
                    )
                });
            Some(col.into_any_element())
        }
    }
}

pub(super) fn render_ribbon_group(
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> AnyElement {
    let mut row_items: Vec<AnyElement> = Vec::new();
    let mut referenced = BTreeSet::new();
    if let Some(ref launcher) = group.dialog_launcher {
        referenced.insert(launcher.descriptor.id);
    }

    if let Some(specs) = ribbon_group_layout_spec(group.id) {
        collect_spec_referenced_slots(specs, &mut referenced);
        for spec in specs {
            if let Some(el) = render_ribbon_item_spec(spec, group, ctx, tab_keytips, cx) {
                row_items.push(el);
            }
        }
    }

    let extra_slots: Vec<&ProjectedSlot> = group
        .slots
        .iter()
        .filter(|s| !referenced.contains(s.descriptor.id))
        .collect();
    if !extra_slots.is_empty() {
        let (top_count, _) = split_slots_into_two_rows(extra_slots.len());
        let (top_slice, bottom_slice) = extra_slots.split_at(top_count);
        let render_slice = |slice: &[&ProjectedSlot]| {
            let mut items = Vec::with_capacity(slice.len());
            for slot in slice {
                let slot_el = render_projected_slot(slot, ctx, cx);
                items.push(wrap_slot_with_keytip(
                    slot_el,
                    slot.descriptor.id,
                    tab_keytips,
                    cx,
                ));
            }
            items
        };
        if bottom_slice.is_empty() {
            row_items.extend(render_slice(top_slice));
        } else {
            row_items.push(
                v_flex()
                    .gap_0p5()
                    .items_start()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(render_slice(top_slice)),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(render_slice(bottom_slice)),
                    )
                    .into_any_element(),
            );
        }
    }

    if group.id == "picture.size" && ctx.image_crop_mode {
        row_items.push(render_crop_mode_pill(
            "ribbon",
            ctx.locale,
            &ctx.on_slot,
            cx,
        ));
    }

    let controls = h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .min_h(px(RIBBON_TALL_BUTTON_PX))
        .children(row_items);

    let launcher_icon = ribbon_launcher_icon(LayoutDirection::global(cx).is_rtl());
    let footer_child: AnyElement = if group.id == "home.styles"
        && let Some(ref open_styles) = ctx.on_open_styles_pane
    {
        let open_cb = Rc::clone(open_styles);
        let tip = catalog(ctx.locale).translate("styles.selectAriaLabel");
        let btn = Button::new("ribbon-styles-pane-launcher")
            .link()
            .xsmall()
            .compact()
            .tooltip(tip)
            .on_click(move |_, window, cx| open_cb(window, cx))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_0p5()
                    .child(div().text_size(px(11.0)).child(group.label.clone()))
                    .child(lucide_15_icon(launcher_icon).size(px(10.0))),
            )
            .into_any_element();
        wrap_help_target(
            btn,
            ctx.help_registry,
            HelpTarget::Panel(ActivePanel::Styles),
            HELP_PRIORITY_CONTROL,
            group.label.clone(),
        )
    } else if let Some(ref launcher) = group.dialog_launcher {
        let on_launch = Rc::clone(&ctx.on_slot);
        let slot_id = launcher.descriptor.id;
        let payload = group
            .dialog_launcher_open_flag
            .then(|| json!({ "dialog": true }));
        let btn = Button::new(SharedString::from(format!(
            "ribbon-dialog-launcher-{}",
            group.id
        )))
        .link()
        .xsmall()
        .compact()
        .disabled(!launcher.state.enabled)
        .tooltip(slot_tooltip_text(launcher))
        .on_click(move |_, window, cx| {
            on_launch(slot_id, payload.clone(), window, cx);
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_0p5()
                .child(div().text_size(px(11.0)).child(group.label.clone()))
                .child(lucide_15_icon(launcher_icon).size(px(10.0))),
        )
        .into_any_element();
        let badged = wrap_slot_with_keytip(btn, slot_id, tab_keytips, cx);
        wrap_help_target(
            badged,
            ctx.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            launcher.label.clone(),
        )
    } else {
        div()
            .text_size(px(11.0))
            .text_color(cx.theme().muted_foreground)
            .child(group.label.clone())
            .into_any_element()
    };

    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_center()
        .items_center()
        .child(footer_child);

    v_flex()
        .flex_none()
        .justify_between()
        .px_1p5()
        .py_0p5()
        .pe(px(8.0), cx)
        .gap_1()
        .border_e(px(1.0), cx)
        .border_color(ctx.tokens.ribbon_border)
        .child(controls)
        .child(footer)
        .into_any_element()
}
