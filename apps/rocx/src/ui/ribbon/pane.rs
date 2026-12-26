use super::*;

pub(super) fn build_rows_with_optional_cascade(
    defs: &[StyleDefinition],
    cascade: Option<&StyleCascade>,
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    if filter == StylesPaneFilter::PageLayouts {
        return Vec::new();
    }
    let mut items: Vec<StylesPaneRow> = defs
        .iter()
        .filter(|d| !d.semi_hidden && filter_matches_style_kind(filter, d.kind))
        .map(|d| StylesPaneRow {
            style: quick_pick_from_def(d, cascade),
            kind: d.kind,
            based_on: d.based_on.clone(),
            depth: 0,
        })
        .collect();
    items.sort_by(|a, b| {
        a.style
            .ui_priority
            .cmp(&b.style.ui_priority)
            .then_with(|| a.style.display_name.cmp(&b.style.display_name))
            .then_with(|| a.style.style_id.cmp(&b.style.style_id))
    });
    if !hierarchical {
        return items;
    }

    let mut id_to_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, row) in items.iter().enumerate() {
        id_to_idx.insert(row.style.style_id.as_str(), idx);
    }
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut roots = Vec::new();
    for (idx, row) in items.iter().enumerate() {
        if let Some(parent_id) = row.based_on.as_deref()
            && let Some(&p_idx) = id_to_idx.get(parent_id)
            && p_idx != idx
        {
            children.entry(p_idx).or_default().push(idx);
        } else {
            roots.push(idx);
        }
    }
    let mut visited = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for root in roots {
        visit_style_hierarchy_dfs(root, 0, &items, &children, &mut visited, &mut out);
    }
    // Emit any disconnected cycles deterministically without infinite recursion.
    for idx in 0..items.len() {
        if !visited.contains(&idx) {
            visit_style_hierarchy_dfs(idx, 0, &items, &children, &mut visited, &mut out);
        }
    }
    out
}

/// Filters and optionally builds a cycle-safe `basedOn` hierarchy over `defs`.
#[must_use]
pub fn build_styles_pane_rows(
    defs: &[StyleDefinition],
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    build_rows_with_optional_cascade(defs, None, filter, hierarchical)
}

/// Builds live typography-resolved Styles pane rows from `session`.
#[must_use]
pub fn build_styles_pane_rows_with_session(
    session: &EditorSession,
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    let pkg = session.package();
    let defs = list_styles(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    build_rows_with_optional_cascade(&defs, Some(&cascade), filter, hierarchical)
}

pub(super) fn active_section_preset_id(session: &EditorSession) -> Option<&'static str> {
    let main = session.package().main_part();
    let body = main
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))?;
    let sect = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"));
    let attr_num = |child: Option<&OoxmlElement>, name: &str, def: i32| {
        child
            .and_then(|e| e.wml_attr(name))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(def)
    };
    let pg_sz = sect.and_then(|s| find_wml_child(s, "pgSz"));
    let pg_mar = sect.and_then(|s| find_wml_child(s, "pgMar"));
    let cols = sect.and_then(|s| find_wml_child(s, "cols"));
    let w = attr_num(pg_sz, "w", 12_240);
    let h = attr_num(pg_sz, "h", 15_840);
    let orient = pg_sz
        .and_then(|e| e.wml_attr("orient"))
        .unwrap_or(if w > h { "landscape" } else { "portrait" });
    let mt = attr_num(pg_mar, "top", 1_440);
    let mr = attr_num(pg_mar, "right", 1_440);
    let mb = attr_num(pg_mar, "bottom", 1_440);
    let ml = attr_num(pg_mar, "left", 1_440);
    let gut = attr_num(pg_mar, "gutter", 0);
    let col_num = attr_num(cols, "num", 1).clamp(1, 45) as u16;
    let col_sep = cols
        .and_then(|e| e.wml_attr("sep"))
        .is_some_and(|v| !matches!(v, "0" | "false"));
    let title_pg = sect
        .and_then(|s| find_wml_child(s, "titlePg"))
        .is_some_and(|e| {
            e.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        });
    let mirror = settings_part_id(session.package())
        .and_then(|sid| session.package().part(&sid))
        .and_then(|part| find_wml_child(&part.root, "mirrorMargins"))
        .is_some_and(|e| {
            e.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        });

    SECTION_PAGE_PRESETS
        .iter()
        .find(|p| {
            p.page_width_twips == w
                && p.page_height_twips == h
                && p.orientation.as_wml_str() == orient
                && p.margin_top_twips == mt
                && p.margin_right_twips == mr
                && p.margin_bottom_twips == mb
                && p.margin_left_twips == ml
                && p.gutter_twips == gut
                && p.columns == col_num
                && p.column_separator == col_sep
                && p.different_first_page == title_pg
                && p.mirror_margins == mirror
        })
        .map(|p| p.id)
}

pub(super) fn render_styles_filter_strip(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tabs = [
        (StylesPaneFilter::All, cat.translate("styles.all")),
        (
            StylesPaneFilter::Paragraph,
            cat.translate("stylesDialog.kindParagraph"),
        ),
        (
            StylesPaneFilter::Character,
            cat.translate("stylesDialog.kindCharacter"),
        ),
        (
            StylesPaneFilter::Table,
            cat.translate("stylesDialog.kindTable"),
        ),
        (StylesPaneFilter::List, cat.translate("styles.kindList")),
        (
            StylesPaneFilter::PageLayouts,
            cat.translate("styles.pageLayouts"),
        ),
    ];
    let mut pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, (filter_kind, label)) in tabs.into_iter().enumerate() {
        let active = props.styles_filter == filter_kind;
        let on_sel = Rc::clone(&props.on_select_styles_filter);
        let mut btn = Button::new(SharedString::from(format!("styles-filter-{idx}")))
            .label(label)
            .xsmall()
            .selected(active)
            .on_click(move |_, window, cx| on_sel(filter_kind, window, cx));
        btn = if active { btn.primary() } else { btn.ghost() };
        pills = pills.child(btn);
    }

    let on_hier = Rc::clone(&props.on_toggle_styles_hierarchical);
    let hier_active = props.styles_hierarchical;
    let mut hier_btn = Button::new("styles-pane-hierarchical")
        .icon(lucide_15_icon(IconName::ListTree))
        .label(cat.translate("styles.hierarchical"))
        .xsmall()
        .disabled(props.styles_filter == StylesPaneFilter::PageLayouts)
        .selected(hier_active)
        .on_click(move |_, window, cx| on_hier(window, cx));
    hier_btn = if hier_active {
        hier_btn.primary()
    } else {
        hier_btn.ghost()
    };

    v_flex()
        .flex_none()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(pills)
        .child(h_flex().flex_row_dir(cx).items_center().child(hier_btn))
        .into_any_element()
}

pub(super) fn render_page_layouts_list(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_preset = active_section_preset_id(&props.state.session);
    let can_apply = slot_state(&props.state.session, "layout.pageSetup").enabled;
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(
            crate::ui::side_panes::side_pane_scroll_padding_right_px(8.0),
        ))
        .gap_1p5();

    for (idx, preset) in section_page_layout_presets().iter().enumerate() {
        let is_active = active_preset == Some(preset.id);
        let cmd_apply = Rc::clone(&props.on_pane_command);
        let cmd_new = Rc::clone(&props.on_pane_command);
        let preset_id = preset.id;

        let card = v_flex()
            .id(SharedString::from(format!("page-preset-{idx}")))
            .p_2()
            .gap_1()
            .rounded_sm()
            .border_1()
            .border_color(if is_active {
                props.tokens.active_chip_border
            } else {
                props.tokens.ribbon_border
            })
            .bg(if is_active {
                props.tokens.active_chip_bg
            } else {
                props.tokens.ribbon_group_bg
            })
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(lucide_15_icon(IconName::LayoutTemplate))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(cat.translate(preset.name_key)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate(preset.description_key)),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("page-preset-apply-{idx}")))
                            .label(cat.translate("styles.applyToSection"))
                            .xsmall()
                            .ghost()
                            .disabled(!can_apply)
                            .on_click(move |_, window, cx| {
                                cmd_apply(
                                    "section.applyPreset",
                                    json!({ "presetId": preset_id, "insertBreak": false }),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("page-preset-new-{idx}")))
                            .label(cat.translate("styles.newSection"))
                            .xsmall()
                            .ghost()
                            .disabled(!can_apply)
                            .on_click(move |_, window, cx| {
                                cmd_new(
                                    "section.applyPreset",
                                    json!({
                                        "presetId": preset_id,
                                        "insertBreak": true,
                                        "breakType": "nextPage"
                                    }),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );
        list = list.child(card);
    }
    list.into_any_element()
}

pub(super) fn render_style_row_quick_actions(
    idx: usize,
    row: &StylesPaneRow,
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let style_id = row.style.style_id.clone();
    let mut actions = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .items_center()
        .gap_0p5();
    if row.kind == StyleKind::Table {
        let on_edit_tbl = Rc::clone(&props.on_slot);
        let sid_tbl = style_id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("styles-row-edit-tbl-{idx}")))
                .icon(lucide_15_icon(IconName::Table))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("styles.editTableStyle"))
                .on_click(move |_, window, cx| {
                    on_edit_tbl(
                        "table.editTableStyle",
                        Some(json!({ "styleId": sid_tbl.clone() })),
                        window,
                        cx,
                    );
                }),
        );
    } else {
        let on_mod = Rc::clone(&props.on_slot);
        let sid_mod = style_id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("styles-row-mod-{idx}")))
                .icon(lucide_15_icon(IconName::SlidersHorizontal))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("stylesDialog.modifyStyle"))
                .on_click(move |_, window, cx| {
                    on_mod(
                        "styles.modify",
                        Some(json!({ "styleId": sid_mod.clone() })),
                        window,
                        cx,
                    );
                }),
        );
        if matches!(row.kind, StyleKind::Paragraph | StyleKind::Character) {
            let on_upd = Rc::clone(&props.on_slot);
            let on_sel_all = Rc::clone(&props.on_pane_command);
            let sid_upd = style_id.clone();
            let sid_all = style_id;
            let update_enabled =
                slot_state(&props.state.session, "style.updateFromSelection").enabled;
            actions = actions
                .child(
                    Button::new(SharedString::from(format!("styles-row-update-{idx}")))
                        .icon(lucide_15_icon(IconName::RotateCw))
                        .xsmall()
                        .ghost()
                        .disabled(!update_enabled)
                        .tooltip(cat.translate("styles.updateFromSelection"))
                        .on_click(move |_, window, cx| {
                            on_upd(
                                "style.updateFromSelection",
                                Some(json!({ "styleId": sid_upd.clone() })),
                                window,
                                cx,
                            );
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("styles-row-select-all-{idx}")))
                        .icon(lucide_15_icon(IconName::Search))
                        .xsmall()
                        .ghost()
                        .tooltip(cat.translate("styles.selectAllInstances"))
                        .on_click(move |_, window, cx| {
                            on_sel_all(
                                "style.selectAllInstances",
                                json!({ "styleId": sid_all.clone() }),
                                window,
                                cx,
                            );
                        }),
                );
        }
    }
    actions.into_any_element()
}

pub(crate) fn render_styles_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_style_id = props.caret_formatting.paragraph_style.style_id.as_deref();
    let gallery_slot = slot_state(&props.state.session, "styles.gallery");
    let spotlight_active = props.state.session.show_style_spotlight();
    let spotlight_header = render_style_spotlight_header(props, cat, cx);
    let filter_strip = render_styles_filter_strip(props, cat, cx);

    let list = if props.styles_filter == StylesPaneFilter::PageLayouts {
        render_page_layouts_list(props, cat, cx)
    } else {
        let rows = build_styles_pane_rows_with_session(
            &props.state.session,
            props.styles_filter,
            props.styles_hierarchical,
        );
        let mut col = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py_2()
            .pl_2()
            .pr(px(
                crate::ui::side_panes::side_pane_scroll_padding_right_px(8.0),
            ))
            .gap_1();

        for (idx, row) in rows.iter().enumerate() {
            let st = &row.style;
            let dispatch = Rc::clone(&props.on_slot);
            let click_preview = props.on_live_preview.clone();
            let style_id = st.style_id.clone();
            let row_kind = row.kind;
            let hover_target = (gallery_slot.enabled
                && matches!(row_kind, StyleKind::Paragraph | StyleKind::Character))
            .then(|| LivePreviewTarget::Style {
                style_id: st.style_id.clone(),
            });
            let selected = active_style_id == Some(st.style_id.as_str());
            let preview_px = st.font_size_pt.clamp(11.0, 16.0);
            let swatch = gpui_kit::rgb(spotlight_rgb_hex(&st.style_id));
            let indent_px = if props.styles_hierarchical {
                (row.depth as f32) * 12.0
            } else {
                0.0
            };
            let table_apply_enabled = row_kind == StyleKind::Table
                && slot_state(&props.state.session, "table.properties").enabled;
            let row_clickable = match row_kind {
                StyleKind::Paragraph | StyleKind::Character => gallery_slot.enabled,
                StyleKind::Table => table_apply_enabled,
                StyleKind::Numbering => false,
            };

            let item = div()
                .id(SharedString::from(format!("styles-pane-item-{idx}")))
                .pl(px(8.0 + indent_px))
                .pr_1p5()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if selected {
                    props.tokens.active_chip_border
                } else {
                    props.tokens.ribbon_border
                })
                .bg(if selected {
                    props.tokens.active_chip_bg
                } else {
                    props.tokens.ribbon_group_bg
                })
                .when(row_clickable, |el| el.cursor_pointer())
                .when(row_clickable, |el| {
                    el.on_click(move |_, window, cx| {
                        clear_live_preview_now(click_preview.as_ref(), window, cx);
                        if row_kind == StyleKind::Table {
                            dispatch(
                                "table.properties",
                                Some(json!({ "styleId": style_id.clone() })),
                                window,
                                cx,
                            );
                        } else {
                            dispatch(
                                "styles.gallery",
                                Some(Value::String(style_id.clone())),
                                window,
                                cx,
                            );
                        }
                    })
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_between()
                        .items_center()
                        .gap_1()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .when(spotlight_active, |row_el| {
                                    row_el.child(
                                        div()
                                            .flex_none()
                                            .w(px(6.0))
                                            .h(px(14.0))
                                            .rounded_sm()
                                            .bg(swatch),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(preview_px))
                                        .font_weight(if st.bold {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .when(st.italic, |d| d.italic())
                                        .when_some(st.color_rgb, |d, hex| {
                                            d.text_color(gpui_kit::rgb(hex))
                                        })
                                        .truncate()
                                        .child(st.display_name.clone()),
                                ),
                        )
                        .child(render_style_row_quick_actions(idx, row, props, cat, cx)),
                );
            col = col.child(attach_hover_preview(
                item,
                hover_target,
                props.on_live_preview.as_ref(),
            ));
        }
        col.into_any_element()
    };

    let new_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.new");
    let mod_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.modify");
    let mng_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.manage");
    let imp_st = HostChromeRouter::import_styles_state(&props.state.session);
    let ins_st = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "styles.inspector",
    );

    let d_new = Rc::clone(&props.on_slot);
    let d_mod = Rc::clone(&props.on_slot);
    let d_mng = Rc::clone(&props.on_slot);
    let d_ins = Rc::clone(&props.on_slot);
    let d_imp = Rc::clone(&props.on_import_styles);

    let footer = h_flex()
        .flex_none()
        .flex_row_dir(cx)
        .flex_wrap()
        .p_2()
        .gap_1()
        .border_t_1()
        .border_color(props.tokens.ribbon_border)
        .child(styles_pane_footer_button(
            "styles-pane-new",
            StylesFooterVisual::Label(cat.translate("stylesDialog.newStyle")),
            &new_st,
            cat.translate("stylesDialog.newStyle"),
            false,
            move |window, cx| d_new("styles.new", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-modify",
            StylesFooterVisual::Label(cat.translate("stylesDialog.modifyStyle")),
            &mod_st,
            cat.translate("stylesDialog.modifyStyle"),
            false,
            move |window, cx| d_mod("styles.modify", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-manage",
            StylesFooterVisual::Label(cat.translate("stylesDialog.manageStyles")),
            &mng_st,
            cat.translate("stylesDialog.manageStyles"),
            false,
            move |window, cx| d_mng("styles.manage", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-import",
            StylesFooterVisual::Icon(IconName::FolderOpen),
            &imp_st,
            cat.translate("stylesDialog.importFromDotx"),
            false,
            move |window, cx| d_imp(window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-inspector",
            StylesFooterVisual::Label(cat.translate("stylesDialog.styleInspector")),
            &ins_st,
            cat.translate("stylesDialog.styleInspector"),
            true,
            move |window, cx| d_ins("styles.inspector", None, window, cx),
        ));

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(spotlight_header)
        .child(filter_strip)
        .child(list)
        .child(footer)
        .into_any_element()
}

pub(super) fn render_styles_pane(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let pane = v_flex()
        .id("rocx-styles-pane")
        .flex_none()
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
        .h_full();
    let content = render_styles_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::Styles)
        .unwrap_or(SidePaneLogicalDividerEdge::Start)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("formattingBar.groups.styles"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}

pub(super) fn styles_pane_footer_button<F>(
    id: &'static str,
    visual: StylesFooterVisual,
    slot: &rocx_commands::SlotState,
    enabled_tip: String,
    ghost: bool,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled || slot.disabled_reason.is_empty() {
        enabled_tip
    } else {
        slot.disabled_reason.clone()
    };
    let mut btn = Button::new(id)
        .xsmall()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        });
    btn = match visual {
        StylesFooterVisual::Label(lbl) => btn.label(lbl),
        StylesFooterVisual::Icon(ico) => btn.icon(lucide_15_icon(ico)),
    };
    if ghost {
        btn.ghost().into_any_element()
    } else {
        btn.outline().into_any_element()
    }
}

pub(super) fn render_inspector_kv_section(
    title: String,
    items: &[(String, String)],
    cx: &App,
) -> AnyElement {
    let mut section = v_flex().gap_1().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    );
    if items.is_empty() {
        return section
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("—"),
            )
            .into_any_element();
    }
    for (k, v) in items {
        section = section.child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(k.clone()),
                )
                .child(div().text_xs().truncate().child(v.clone())),
        );
    }
    section.into_any_element()
}

pub(crate) fn render_style_inspector_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let sum = props.inspector;
    let normal_fallback = cat.translate("styles.normal");
    let p_style_text = sum
        .paragraph_style_name
        .as_deref()
        .or(sum.paragraph_style_id.as_deref())
        .unwrap_or(normal_fallback.as_str())
        .to_owned();
    let chain_text = sum.inheritance_chain.join(" → ");
    let clear_slot = slot_state(&props.state.session, "text.clearFormatting");
    let on_clear = Rc::clone(&props.on_clear_direct_formatting);

    let body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_3()
        .pl_3()
        .pr(px(
            crate::ui::side_panes::side_pane_scroll_padding_right_px(12.0),
        ))
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate("stylesDialog.kindParagraph")),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(p_style_text),
                )
                .when(sum.inheritance_chain.len() > 1, |group| {
                    group.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(chain_text),
                    )
                })
                .when_some(sum.character_style_name.clone(), |group, name| {
                    group
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(cat.translate("stylesDialog.kindCharacter")),
                        )
                        .child(div().text_sm().child(name))
                }),
        )
        .child(render_inspector_kv_section(
            cat.translate("dialogs.paragraph.title"),
            &sum.direct_paragraph_overrides,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("formattingBar.groups.font"),
            &sum.direct_run_overrides,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("styles.normalText"),
            &sum.effective_paragraph_summary,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("formattingBar.groups.textFormatting"),
            &sum.effective_run_summary,
            cx,
        ));

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(body)
        .child(
            div()
                .p_2()
                .border_t_1()
                .border_color(props.tokens.ribbon_border)
                .child(
                    Button::new("style-inspector-clear-direct-btn")
                        .icon(lucide_15_icon(IconName::Eraser))
                        .label(cat.translate("formattingBar.clearFormatting"))
                        .small()
                        .outline()
                        .disabled(!clear_slot.enabled)
                        .tooltip(if clear_slot.enabled {
                            cat.translate("formattingBar.clearFormatting")
                        } else {
                            clear_slot.disabled_reason
                        })
                        .on_click(move |_, window, cx| on_clear(window, cx)),
                ),
        )
        .into_any_element()
}

pub(super) fn render_style_inspector_pane(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pane = v_flex()
        .id("rocx-style-inspector-pane")
        .flex_none()
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
        .h_full();
    let content = render_style_inspector_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::StyleInspector)
        .unwrap_or(SidePaneLogicalDividerEdge::Start)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("stylesDialog.styleInspector"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}
