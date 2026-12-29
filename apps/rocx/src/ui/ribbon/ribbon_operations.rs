use super::*;

/// Summarizes applied styles and direct overrides using pre-resolved [`CaretResolvedFormatting`].
#[must_use]
pub fn build_style_inspector_summary_with_cascade(
    session: &EditorSession,
    caret_fmt: &CaretResolvedFormatting,
) -> StyleInspectorSummary {
    let pkg = session.package();
    let cat = catalog(session.locale());
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let caret = session.selection().focus();
    let story = session.selection().story();
    let para_opt =
        story_part_ref(pkg, story).and_then(|part| find_element_in_part(part, caret.paragraph_id));
    let ppr_opt = para_opt.and_then(|p| find_wml_child(p, "pPr"));
    let direct_p_style = ppr_opt
        .and_then(|ppr| find_wml_child(ppr, "pStyle"))
        .and_then(|el| el.wml_attr("val"))
        .map(str::to_owned);

    let effective_p_style_id = direct_p_style.or_else(|| {
        caret_fmt
            .paragraph_style
            .style_id
            .as_deref()
            .map(str::to_owned)
    });

    let chain_defs = effective_p_style_id
        .as_deref()
        .map(|sid| resolve_style_chain(pkg, sid))
        .unwrap_or_default();
    let paragraph_style_name = chain_defs
        .last()
        .map(|d| {
            if d.name.trim().is_empty() {
                d.style_id.clone()
            } else {
                d.name.clone()
            }
        })
        .or_else(|| effective_p_style_id.clone());
    let inheritance_chain = chain_defs
        .iter()
        .map(|d| {
            if d.name.trim().is_empty() {
                d.style_id.clone()
            } else {
                d.name.clone()
            }
        })
        .collect();

    let run_opt = para_opt.and_then(|p| active_run_at_caret(p, caret.utf16_offset));
    let rpr_opt = run_opt.and_then(|r| find_wml_child(r, "rPr")).or_else(|| {
        if run_opt.is_none() {
            ppr_opt.and_then(|ppr| find_wml_child(ppr, "rPr"))
        } else {
            None
        }
    });

    let (character_style_id, direct_run_overrides) = if session.selection().is_collapsed()
        && let Some(pending) = session.pending_run_props()
    {
        let char_style = pending
            .iter()
            .find(|p| p.local_name == "rStyle")
            .and_then(|p| p.attributes.get("val"))
            .cloned()
            .or_else(|| {
                rpr_opt
                    .and_then(|rpr| find_wml_child(rpr, "rStyle"))
                    .and_then(|el| el.wml_attr("val"))
                    .map(str::to_owned)
            });
        (char_style, collect_direct_r_overrides_props(pending, cat))
    } else {
        let char_style = rpr_opt
            .and_then(|rpr| find_wml_child(rpr, "rStyle"))
            .and_then(|el| el.wml_attr("val"))
            .map(str::to_owned);
        let overrides = rpr_opt
            .map(|rpr| collect_direct_r_overrides_elem(rpr, cat))
            .unwrap_or_default();
        (char_style, overrides)
    };

    let direct_paragraph_overrides = ppr_opt
        .map(|ppr| collect_direct_p_overrides(ppr, cat))
        .unwrap_or_default();
    let has_direct_formatting =
        !direct_paragraph_overrides.is_empty() || !direct_run_overrides.is_empty();

    let p = &caret_fmt.paragraph_style;
    let effective_paragraph_summary = vec![
        (
            cat.translate("revisions.formattingDetails.alignment"),
            format_paragraph_alignment(p.alignment, cat),
        ),
        (
            cat.translate("revisions.formattingDetails.spaceBefore"),
            format!("{:.1} {pt_unit}", p.space_before_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.spaceAfter"),
            format!("{:.1} {pt_unit}", p.space_after_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.leftIndent"),
            format!("{:.1} {pt_unit}", p.indent_left_pt),
        ),
    ];

    let r = &caret_fmt.run_style;
    let effective_run_summary = vec![
        (
            cat.translate("revisions.formattingDetails.fontFamily"),
            caret_fmt.font_family.clone(),
        ),
        (
            cat.translate("revisions.formattingDetails.fontSize"),
            format!("{:.1} {pt_unit}", caret_fmt.font_size_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.bold"),
            yes_no_label(r.is_bold(), cat),
        ),
        (
            cat.translate("revisions.formattingDetails.italic"),
            yes_no_label(r.is_italic(), cat),
        ),
    ];

    let selected = rocx_commands::commands::styles::selection_styles(session);
    let mut paragraph_style_name = paragraph_style_name;
    let mut paragraph_style_id = effective_p_style_id;
    let mut inheritance_chain: Vec<String> = inheritance_chain;
    let mut character_style_id = character_style_id;
    if let Some(styles) = selected.as_ref() {
        if styles.mixed_paragraph {
            paragraph_style_id = None;
            paragraph_style_name = Some(cat.translate("dialogs.paragraph.mixed"));
            inheritance_chain.clear();
        }
        character_style_id = styles.character.clone();
    }
    let character_style_name = if selected.is_some_and(|s| s.mixed_character) {
        character_style_id = None;
        Some(cat.translate("dialogs.paragraph.mixed"))
    } else {
        character_style_id.as_ref().map(|id| {
            rocx_store::get_style(pkg, id)
                .map(|d| d.name)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| id.clone())
        })
    };
    StyleInspectorSummary {
        paragraph_style_id,
        paragraph_style_name,
        character_style_id,
        character_style_name,
        inheritance_chain,
        direct_paragraph_overrides,
        direct_run_overrides,
        effective_paragraph_summary,
        effective_run_summary,
        has_direct_formatting,
    }
}

/// Summarizes applied paragraph/character styles plus direct paragraph and run overrides at caret.
#[must_use]
pub fn build_style_inspector_summary(session: &EditorSession) -> StyleInspectorSummary {
    let caret_fmt = resolve_caret_formatting(session);
    build_style_inspector_summary_with_cascade(session, &caret_fmt)
}

pub(super) fn render_qat_customize_button(props: &QatHeaderProps<'_>, cat: &Catalog) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let items = build_toolbar_customize_menu_items(
        "qat",
        &props.state.chrome.qat_slots,
        props.state.session.locale(),
        &vis,
    );
    let reset_label = cat.translate("qat.resetDefaults");
    let tip = cat.translate("qat.customize");
    let on_toggle = Rc::clone(&props.on_toggle_qat_slot);
    let on_reset = Rc::clone(&props.on_reset_qat_slots);

    Button::new("qat-customize-btn")
        .icon(lucide_15_icon(IconName::EllipsisVertical))
        .small()
        .ghost()
        .tooltip(tip)
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            populate_toolbar_customize_menu(menu, &items, &reset_label, &on_toggle, &on_reset)
        })
        .into_any_element()
}

/// Renders the top Quick Access Toolbar + centered filename/dirty/`[Template]` + mode switcher.
#[must_use]
pub fn render_qat_title_header(props: &QatHeaderProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let projected_qat =
        HostChromeRouter::project_qat_slots(&props.state.session, &props.state.chrome);
    let mut left = h_flex().flex_row_dir(cx).gap_1p5().items_center();
    if let Some(brand_icon) = render_brand_icon(48, cx) {
        left = left.child(
            div().id("rocx-qat-brand-mark").flex_none().pr_1p5().child(
                img(ImageSource::Render(brand_icon))
                    .w(px(24.0))
                    .h(px(24.0))
                    .object_fit(ObjectFit::Contain),
            ),
        );
    }

    let qat_keytips = (props.keytips.active && props.keytips.layer == KeyTipLayer::TopBar)
        .then(|| qat_keytip_entries(&props.state.chrome.qat_slots));
    let qat_len = projected_qat.len();
    let qat_drop_idx = props.toolbar_custom.and_then(|c| {
        c.drag_state
            .as_ref()
            .filter(|d| d.toolbar_id == "qat")
            .map(|d| d.hover_index)
    });
    if let Some(custom) = props.toolbar_custom {
        reset_toolbar_bounds_slot_count(&custom.item_bounds, "qat", qat_len);
    }
    for (idx, projected) in projected_qat.into_iter().enumerate() {
        if qat_drop_idx == Some(idx) {
            left = left.child(render_toolbar_drop_bar(cx));
        }
        let slot_id = projected.descriptor.id;
        let slot_label = projected.label.clone();
        let tip = if !projected.state.enabled && !projected.state.disabled_reason.is_empty() {
            format!("{} — {}", projected.label, projected.state.disabled_reason)
        } else {
            projected.label
        };
        let dispatch = Rc::clone(&props.on_slot);
        let btn = Button::new(SharedString::from(format!("qat-{slot_id}")))
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .large()
            .ghost()
            .disabled(!projected.state.enabled)
            .tooltip(tip)
            .on_click(move |_, window, cx| dispatch(slot_id, None, window, cx))
            .into_any_element();
        let badged = if let Some(ref entries) = qat_keytips
            && let Some(entry) = entries.get(idx)
            && entry.code.starts_with(&props.keytips.buffer)
        {
            wrap_with_keytip_badge(btn, entry.code, &props.keytips.buffer, cx)
        } else {
            btn
        };
        let movable = match props.toolbar_custom {
            Some(custom) => wrap_movable_toolbar_slot(badged, "qat", slot_id, idx, custom),
            None => badged,
        };
        let child = wrap_help_target(
            movable,
            props.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            slot_label,
        );
        left = left.child(child);
    }
    if let Some(drop_idx) = qat_drop_idx
        && drop_idx >= qat_len
    {
        left = left.child(render_toolbar_drop_bar(cx));
    }
    left = left.child(render_qat_customize_button(props, cat));

    let title_str = props.state.window_title();

    let center = h_flex().flex_row_dir(cx).gap_2().items_center().child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
            .child(title_str),
    );

    let right = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .when_some(props.state.chrome.last_status_banner.clone(), |row, msg| {
            let color = props
                .tokens
                .status_banner_fg(props.state.chrome.last_status_banner_kind);
            row.child(div().text_xs().text_color(color).child(msg))
        })
        .when_some(props.state.chrome.control_badge.clone(), |row, badge| {
            row.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(badge),
            )
        });

    let qat_label: SharedString = cat.translate("qat.customize").into();
    h_flex()
        .id("rocx-qat-header")
        .relative()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.qat_bg)
        .child(left)
        .child(center)
        .child(right)
        .when_some(props.help_registry, |el, reg| {
            let reg = reg.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Qat,
                            HELP_PRIORITY_CONTAINER,
                            qat_label.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        })
        .into_any_element()
}

/// Maps an [`EditionActionCategory`] to its standard Lucide icon across Ribbon and Backstage.
#[must_use]
pub(crate) const fn edition_action_icon(category: EditionActionCategory) -> IconName {
    match category {
        EditionActionCategory::Export => IconName::FileOutput,
        EditionActionCategory::Security => IconName::ShieldCheck,
        EditionActionCategory::Governance => IconName::Tag,
    }
}

/// Collects edition-supplied tool actions shown on the `Tools` ribbon tab: eligible non-Export
/// `ui_actions` combined with `tools_menu_actions`, deduplicated by action ID in insertion order.
#[must_use]
pub(crate) fn collect_ribbon_tools_edition_actions(
    state: &DocumentWindowState,
) -> Vec<EditionActionDescriptor> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for action in state
        .edition_hooks
        .ui_actions(&state.session, &state.profile)
    {
        if action.category != EditionActionCategory::Export
            && state.edition_hooks.show_in_ribbon_tools(&action.id)
            && seen.insert(action.id.clone())
        {
            out.push(action);
        }
    }
    for action in state.edition_hooks.tools_menu_actions(&state.session) {
        if state.edition_hooks.show_in_ribbon_tools(&action.id) && seen.insert(action.id.clone()) {
            out.push(action);
        }
    }
    out
}

pub(super) fn render_edition_tools_ribbon_group(
    edition_name: &'static str,
    actions: &[EditionActionDescriptor],
    on_edition_action: &EditionActionDispatcher,
    tokens: ChromeUiTokens,
    cx: &App,
) -> AnyElement {
    let (top_count, _) = split_slots_into_two_rows(actions.len());
    let (top_slice, bottom_slice) = actions.split_at(top_count);
    let render_slice = |slice: &[EditionActionDescriptor]| {
        slice
            .iter()
            .map(|action| {
                let aid = action.id.clone();
                let on_ed = Rc::clone(on_edition_action);
                Button::new(SharedString::from(format!("ribbon-edition-tool-{aid}")))
                    .icon(lucide_15_icon(edition_action_icon(action.category)))
                    .label(action.label.clone())
                    .h(px(RIBBON_ICON_BUTTON_PX))
                    .px_1p5()
                    .text_xs()
                    .ghost()
                    .tooltip(action.label.clone())
                    .on_click(move |_, window, cx| on_ed(aid.clone(), window, cx))
                    .into_any_element()
            })
            .collect::<Vec<_>>()
    };

    let controls_child: AnyElement = if bottom_slice.is_empty() {
        h_flex()
            .flex_row_dir(cx)
            .gap_1()
            .items_center()
            .children(render_slice(top_slice))
            .into_any_element()
    } else {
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
            .into_any_element()
    };

    let controls = h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .min_h(px(RIBBON_TALL_BUTTON_PX))
        .child(controls_child);

    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_center()
        .items_center()
        .child(
            div()
                .text_size(px(11.0))
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(edition_name),
        );

    v_flex()
        .id("ribbon-group-tools-edition")
        .flex_none()
        .justify_between()
        .px_1p5()
        .py_0p5()
        .pe(px(8.0), cx)
        .gap_1()
        .border_e(px(1.0), cx)
        .border_color(tokens.ribbon_border)
        .child(controls)
        .child(footer)
        .into_any_element()
}

pub(super) fn render_ribbon_groups_strip(
    id: &'static str,
    tab: Option<&ProjectedRibbonTab>,
    slot_ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    edition_tools: Option<(
        &'static str,
        &[EditionActionDescriptor],
        &EditionActionDispatcher,
    )>,
    tokens: ChromeUiTokens,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut groups_row = h_flex()
        .id(id)
        .flex_row_dir(cx)
        .w_full()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_stretch()
        .overflow_x_scroll()
        .bg(tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(tokens.ribbon_border);

    if let Some(tab) = tab {
        for group in &tab.groups {
            let grp = render_ribbon_group(group, slot_ctx, tab_keytips, cx);
            groups_row = groups_row.child(wrap_help_target(
                grp,
                slot_ctx.help_registry,
                HelpTarget::RibbonGroup {
                    tab_id: tab.id,
                    group_id: group.id,
                },
                HELP_PRIORITY_CONTAINER,
                group.label.clone(),
            ));
        }
        if tab.id == "tools"
            && let Some((edition_name, actions, on_edition_action)) = edition_tools
            && !actions.is_empty()
        {
            groups_row = groups_row.child(render_edition_tools_ribbon_group(
                edition_name,
                actions,
                on_edition_action,
                tokens,
                cx,
            ));
        }
    }
    groups_row
}

pub(super) fn render_ribbon_flyout_overlay(
    tab: &ProjectedRibbonTab,
    slot_ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    edition_tools: Option<(
        &'static str,
        &[EditionActionDescriptor],
        &EditionActionDispatcher,
    )>,
    tokens: ChromeUiTokens,
    tab_bounds: Bounds<Pixels>,
    cx: &App,
) -> AnyElement {
    let strip = render_ribbon_groups_strip(
        "rocx-ribbon-flyout-strip",
        Some(tab),
        slot_ctx,
        tab_keytips,
        edition_tools,
        tokens,
        cx,
    )
    .shadow_md()
    .on_mouse_down(MouseButton::Left, |_, _, cx| {
        cx.stop_propagation();
    });
    let mut placed = anchored()
        .anchor(Anchor::TopLeft)
        .snap_to_window_with_margin(px(4.0));
    if tab_bounds.size.height > px(0.0) {
        placed = placed.attach(tab_bounds, Anchor::BottomLeft);
    } else {
        placed = placed.position(point(px(0.0), px(88.0)));
    }
    let width = if tab_bounds.size.width > px(100.0) {
        tab_bounds.size.width
    } else {
        px(960.0)
    };
    deferred(
        placed.child(
            div()
                .w(width)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(strip),
        ),
    )
    .with_priority(POPUP_PRIORITY)
    .into_any_element()
}

pub(super) fn ribbon_tab_accent(tab_id: &str, tokens: ChromeUiTokens) -> Option<gpui_kit::Hsla> {
    match tab_id {
        "table" | "headerFooter" => Some(tokens.contextual_table_accent),
        "picture" | "equation" | "shape" => Some(tokens.contextual_picture_accent),
        _ => None,
    }
}

/// Resolves the index in `headers` that should appear selected in the Modern Ribbon tab bar.
pub(super) fn selected_ribbon_tab_index(
    headers: &[RibbonTabHeader],
    active_ribbon_tab: &str,
    backstage_open: bool,
) -> Option<usize> {
    if backstage_open {
        headers.iter().position(|t| t.is_backstage)
    } else {
        headers
            .iter()
            .position(|t| !t.is_backstage && t.id == active_ribbon_tab)
            .or_else(|| headers.iter().position(|t| !t.is_backstage))
    }
}

/// Resolves the non-backstage ribbon tab ID whose command strip should be displayed.
pub(super) fn active_strip_tab_id(
    headers: &[RibbonTabHeader],
    active_ribbon_tab: &str,
) -> Option<&'static str> {
    headers
        .iter()
        .find(|t| !t.is_backstage && t.id == active_ribbon_tab)
        .or_else(|| headers.iter().find(|t| !t.is_backstage))
        .map(|t| t.id)
}

/// Renders Mode 1 Modern Word Ribbon TabBar + active Ribbon group strip (or transient flyout when collapsed).
#[must_use]
pub fn render_ribbon_tabs_and_strip(props: &RibbonRenderProps<'_>, cx: &App) -> AnyElement {
    let headers = HostChromeRouter::visible_ribbon_tab_headers_for_chrome(
        &props.state.session,
        &props.state.chrome,
    );

    let cat = catalog(props.state.session.locale());
    let show_top_keytips = props.keytips.active && props.keytips.layer == KeyTipLayer::TopBar;
    let keytip_buf = props.keytips.buffer.as_str();

    let selected_tab_ix = selected_ribbon_tab_index(
        &headers,
        props.state.chrome.active_ribbon_tab,
        props.state.chrome.backstage_open,
    );

    let tab_ids: Vec<&'static str> = headers.iter().map(|t| t.id).collect();
    let on_tab_click = Rc::clone(&props.on_select_tab);
    let mut tab_bar = TabBar::new("rocx-ribbon-tabs")
        .underline()
        .when_some(selected_tab_ix, |bar, ix| bar.selected_index(ix))
        .on_click(move |ix, window, cx| {
            if let Some(tab_id) = tab_ids.get(*ix) {
                on_tab_click(tab_id, window, cx);
            }
        });

    for tab in &headers {
        let mut item = Tab::new().label(tab.label.clone());
        if let Some(accent) = ribbon_tab_accent(tab.id, props.tokens) {
            item = item.text_color(accent);
        }
        if show_top_keytips
            && let Some(code) = tab_keytip_code(tab.id)
            && code.starts_with(keytip_buf)
        {
            item = item.suffix(render_keytip_badge(code, keytip_buf, cx));
        }
        if let Some(reg) = props.help_registry {
            let reg = reg.clone();
            let tid = tab.id;
            let lbl: SharedString = tab.label.clone().into();
            item = item.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::RibbonTab(tid),
                            HELP_PRIORITY_CONTROL,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        tab_bar = tab_bar.child(item);
    }

    let collapsed = props.state.chrome.ribbon_collapsed;
    let chevron_icon = if collapsed {
        IconName::ChevronDown
    } else {
        IconName::ChevronUp
    };
    let on_collapse = Rc::clone(&props.on_slot);
    let collapse_btn = wrap_help_target(
        Button::new("ribbon-collapse-chevron")
            .icon(lucide_15_icon(chevron_icon))
            .small()
            .ghost()
            .tooltip(cat.translate("view.ribbonCollapsed"))
            .on_click(move |_, window, cx| on_collapse("view.ribbonCollapsed", None, window, cx))
            .into_any_element(),
        props.help_registry,
        HelpTarget::Slot("view.ribbonCollapsed"),
        HELP_PRIORITY_CONTROL,
        cat.translate("view.ribbonCollapsed"),
    );

    let caret_fmt = props.caret_formatting;
    let slot_ctx = SlotRenderContext {
        id_prefix: "ribbon",
        locale: props.state.session.locale(),
        compact: false,
        fonts: props.fonts,
        styles: props.styles,
        active_style_id: caret_fmt.paragraph_style.style_id.as_deref(),
        citation_style: props.package_meta.citation_style,
        active_color_scheme: props.package_meta.active_color_scheme,
        active_font_scheme: props.package_meta.active_font_scheme,
        current_font_family: &caret_fmt.font_family,
        current_font_size_pt: caret_fmt.font_size_pt,
        font_size_input: props.font_size_input,
        active_slot_colors: Some(&props.state.chrome.toolbar_color_feedback),
        in_table: crate::chrome_router::selection_in_table(&props.state.session),
        active_border_style: props.state.chrome.active_border_style,
        on_set_border_style: props.on_set_border_style.clone(),
        current_line_spacing_multiple: crate::ui::slot_widgets::line_spacing_multiple_from_style(
            caret_fmt.paragraph_style.line_spacing,
        ),
        current_zoom: props.state.session.zoom(),
        markup_mode: props.state.session.markup_mode(),
        markup_filter: props.state.session.markup_filter(),
        ui_theme_preference: props.state.session.ui_theme_preference(),
        ui_scale: props.state.session.ui_scale(),
        grid_config: props.state.session.grid_config().sanitized(),
        reviewers: props.reviewers,
        author_colors: props.author_colors,
        image_crop_mode: props.state.chrome.image_crop_mode,
        hf_header_distance_twips: props.package_meta.hf_header_distance_twips,
        hf_footer_distance_twips: props.package_meta.hf_footer_distance_twips,
        tokens: props.tokens,
        on_slot: Rc::clone(&props.on_slot),
        on_open_styles_pane: Some(Rc::clone(&props.on_open_styles_pane)),
        on_live_preview: props.on_live_preview.clone(),
        on_open_color_picker: props.on_open_color_picker.clone(),
        help_registry: props.help_registry,
    };

    let show_inline_strip = !props.state.chrome.backstage_open && !collapsed;
    let active_tab_id = active_strip_tab_id(&headers, props.state.chrome.active_ribbon_tab);
    let active_tab = show_inline_strip
        .then_some(active_tab_id)
        .flatten()
        .and_then(|id| {
            HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, id)
        });
    let flyout_tab = if collapsed
        && !props.state.chrome.backstage_open
        && !props.state.chrome.start_screen.visible
        && !props.state.chrome.document_library.visible
        && props.state.chrome.active_dialog == ActiveDialog::None
    {
        props
            .state
            .chrome
            .ribbon_flyout_tab
            .filter(|fid| headers.iter().any(|t| !t.is_backstage && t.id == *fid))
            .and_then(|fid| {
                HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, fid)
            })
    } else {
        None
    };

    let show_tools_strip = active_tab.as_ref().is_some_and(|t| t.id == "tools")
        || flyout_tab.as_ref().is_some_and(|t| t.id == "tools");
    let ribbon_edition_tools = if show_tools_strip {
        collect_ribbon_tools_edition_actions(props.state)
    } else {
        Vec::new()
    };
    let edition_tools_arg = (!ribbon_edition_tools.is_empty()).then_some((
        props.state.edition_display_name,
        ribbon_edition_tools.as_slice(),
        &props.on_edition_action,
    ));

    let tab_bounds_cell = Rc::clone(&props.tab_bar_bounds);
    let recorded_bounds = props.tab_bar_bounds.get();

    let tab_keytips = if props.keytips.active
        && let KeyTipLayer::TabCommands(tid) = props.keytips.layer
    {
        Some((tid, props.keytips.buffer.as_str()))
    } else {
        None
    };

    v_flex()
        .id("rocx-ribbon-chrome")
        .flex_none()
        .w_full()
        .bg(props.tokens.ribbon_tab_bar_bg)
        .child(
            h_flex()
                .id("rocx-ribbon-tab-row")
                .relative()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .w_full()
                .px_2()
                .pt_1()
                .border_b_1()
                .border_color(props.tokens.ribbon_border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(div().flex_1().min_w_0().child(tab_bar))
                .child(
                    h_flex()
                        .flex_none()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .pr_1()
                        .when(!props.state.chrome.backstage_open, |row| {
                            let vis = props.state.chrome.feature_visibility;
                            let master_subdocs = if vis.is_enabled(FeatureGroup::LargeDocuments) {
                                list_master_subdocs(props.state.session.package())
                            } else {
                                Vec::new()
                            };
                            row.when(!master_subdocs.is_empty(), |r| {
                                r.child(wrap_help_target(
                                    render_master_subdocs_menu_button(
                                        "ribbon-master-subdocs-btn",
                                        props.state.session.locale(),
                                        props.state.session.lifecycle().source_path.as_deref(),
                                        &master_subdocs,
                                        Rc::clone(&props.on_open_master_subdoc),
                                        cx,
                                    ),
                                    props.help_registry,
                                    HelpTarget::Slot("master.manage"),
                                    HELP_PRIORITY_CONTROL,
                                    cat.translate("desktop.masterBarButton"),
                                ))
                            })
                            .child(wrap_help_target(
                                render_editor_mode_menu(
                                    "ribbon-editor-mode-btn",
                                    &props.state.session,
                                    vis.is_enabled(FeatureGroup::Reviewing),
                                    Rc::clone(&props.on_slot),
                                    cx,
                                ),
                                props.help_registry,
                                HelpTarget::Slot("view.editorMode"),
                                HELP_PRIORITY_CONTROL,
                                cat.translate("view.editorMode"),
                            ))
                        })
                        .child(collapse_btn),
                )
                .child(
                    canvas(
                        move |bounds, _, _| tab_bounds_cell.set(bounds),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                ),
        )
        .when(show_inline_strip, |container| {
            container.child(render_ribbon_groups_strip(
                "rocx-ribbon-strip",
                active_tab.as_ref(),
                &slot_ctx,
                tab_keytips,
                edition_tools_arg,
                props.tokens,
                cx,
            ))
        })
        .when_some(flyout_tab, |container, tab| {
            container.child(render_ribbon_flyout_overlay(
                &tab,
                &slot_ctx,
                tab_keytips,
                edition_tools_arg,
                props.tokens,
                recorded_bounds,
                cx,
            ))
        })
        .into_any_element()
}
