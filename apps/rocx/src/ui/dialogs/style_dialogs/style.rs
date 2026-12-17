use super::*;

pub(super) fn table_region_key(region: Option<TableStyleRegion>) -> Option<&'static str> {
    region.map(TableStyleRegion::as_wml_str)
}

pub(super) fn extract_shd_fill_hex(props: &[OoxmlProperty]) -> String {
    let Some(raw) = props
        .iter()
        .find(|p| p.local_name == "shd")
        .and_then(|p| p.attributes.get("fill"))
    else {
        return "clear".to_owned();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("clear")
    {
        "clear".to_owned()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

pub(super) fn extract_border_val_and_color(
    tc_borders: &[TableBorderWrite],
    tbl_borders: &[TableBorderWrite],
) -> Option<(&'static str, String)> {
    let list = if !tc_borders.is_empty() {
        tc_borders
    } else {
        tbl_borders
    };
    let edge = list
        .iter()
        .find(|b| b.val != "nil")
        .or_else(|| list.first())?;
    let val = match edge.val.as_str() {
        "none" | "nil" => "none",
        "double" => "double",
        "dashed" => "dashed",
        "dotted" => "dotted",
        _ => "single",
    };
    let color = edge
        .color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map_or_else(|| "000000".to_owned(), str::to_ascii_uppercase);
    Some((val, color))
}

pub(super) fn extract_rpr_style_attrs(
    r_pr: &[OoxmlProperty],
) -> (bool, bool, String, Vec<OoxmlProperty>) {
    let flag_on = |name: &str| {
        r_pr.iter()
            .rfind(|p| p.local_name == name)
            .is_some_and(|p| {
                p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
            })
    };
    let bold = flag_on("b");
    let italic = flag_on("i");
    let text_color = r_pr
        .iter()
        .rfind(|p| p.local_name == "color")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map_or_else(String::new, str::to_ascii_uppercase);
    let preserved: Vec<OoxmlProperty> = r_pr
        .iter()
        .filter(|p| !matches!(p.local_name.as_str(), "b" | "i" | "color"))
        .cloned()
        .collect();
    (bold, italic, text_color, preserved)
}

pub(super) fn extract_tc_valign(tc_pr: &[OoxmlProperty]) -> String {
    match tc_pr
        .iter()
        .rfind(|p| p.local_name == "vAlign")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
    {
        Some("top") => "top".to_owned(),
        Some("center") => "center".to_owned(),
        Some("bottom") => "bottom".to_owned(),
        _ => String::new(),
    }
}

pub(super) fn extract_band_size_text(tbl_pr: &[OoxmlProperty], local_name: &str) -> String {
    tbl_pr
        .iter()
        .rfind(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&n| (1..=8).contains(&n))
        .map_or_else(|| "1".to_owned(), |n| n.to_string())
}

pub(super) fn sanitize_table_style_id(base: &str, existing: &[String], fallback: &str) -> String {
    let mut cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        cleaned = fallback.to_owned();
    }
    if cleaned.len() > 48 {
        cleaned.truncate(48);
    }
    if !existing.iter().any(|id| id == &cleaned) {
        return cleaned;
    }
    for n in 2..=999u32 {
        let candidate = format!("{cleaned}{n}");
        if !existing.iter().any(|id| id == &candidate) {
            return candidate;
        }
    }
    format!("{cleaned}_New")
}

pub(super) fn active_table_style_at_caret(session: &EditorSession) -> Option<String> {
    if !matches!(session.selection().story(), rocx_store::StoryScope::Body) {
        return None;
    }
    let body = session.store().body();
    let mut cur = Some(session.ordered_selection().start.paragraph_id);
    while let Some(id) = cur {
        if let Some(elem) = rocx_store::ops::find_element_in_part(session.package().main_part(), id)
            && elem.kind == rocx_store::NodeKind::Table
        {
            return elem
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml("tblPr"))
                .and_then(|tp| {
                    tp.children
                        .iter()
                        .filter_map(rocx_store::OoxmlNode::as_element)
                        .find(|e| e.is_wml("tblStyle"))
                })
                .and_then(|ts| ts.wml_attr("val"))
                .map(ToOwned::to_owned);
        }
        cur = body.index().parent_of(id);
    }
    None
}

pub(super) fn style_list_row(
    id: SharedString,
    label: String,
    selected: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .id(id)
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer();
    row = if selected {
        row.bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
    } else {
        row.text_color(cx.theme().foreground)
            .hover(|s| s.bg(cx.theme().accent))
    };

    let mut check_slot = div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if selected {
        check_slot = check_slot.child(lucide_15_icon(IconName::Check));
    }

    row.child(check_slot)
        .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
        .on_click(move |_, window, app| on_click(window, app))
        .into_any_element()
}

pub(super) fn build_style_search_list_picker(
    host: &super::super::DialogHost,
    spec: StyleListPickerSpec<'_>,
    on_select: StyleSelectCallback,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex().w_full().min_w_0().gap_0p5();
    for (idx, (style_id, label, selected)) in spec.items.iter().enumerate() {
        let cb = Rc::clone(&on_select);
        let target_id = style_id.clone();
        list = list.child(style_list_row(
            SharedString::from(format!("{}-{idx}", spec.id_prefix)),
            label.clone(),
            *selected,
            move |window, app| cb(target_id.clone(), window, app),
            cx,
        ));
    }

    let mut listbox = div()
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden();
    listbox = if let Some(h) = spec.list_height_px {
        listbox.h(px(h))
    } else {
        listbox.flex_1().min_h(px(0.0))
    };
    listbox = listbox.child(
        v_flex()
            .size_full()
            .p_1()
            .pb_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .child(list)
            .overflow_y_scrollbar()
            .id(spec.scroll_id),
    );

    let mut col = v_flex().w_full().min_w_0().gap_1();
    if spec.list_height_px.is_none() {
        col = col.h_full().min_h(px(0.0));
    }
    col.child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .truncate()
            .child(spec.label),
    )
    .child(input_control_full_width(host, spec.search_key))
    .child(listbox)
    .into_any_element()
}

pub(super) fn compact_style_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

pub(super) fn style_font_picker_label(current_family: &str, cat: &Catalog) -> String {
    let trimmed = current_family.trim();
    if trimmed.is_empty() {
        cat.translate("revisions.formattingDetails.default")
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn set_style_font_family(
    view: &mut AppWorkspaceView,
    target: StyleDialogTarget,
    family: String,
) {
    match target {
        StyleDialogTarget::New => view.dialog_host.new_style.font_family = family,
        StyleDialogTarget::Modify => view.dialog_host.modify_style.font_family = family,
    }
}

pub(super) fn build_style_font_picker(
    target: StyleDialogTarget,
    current_family: &str,
    font_catalog: Arc<[String]>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let families: Arc<[String]> = if font_catalog.is_empty() {
        Arc::from(cx.text_system().all_font_names())
    } else {
        font_catalog
    };
    let active_family = Some(current_family.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let default_label = cat.translate("revisions.formattingDetails.default");
    let button_label = style_font_picker_label(current_family, cat);

    Button::new(target.font_picker_id())
        .small()
        .outline()
        .w_full()
        .min_w(px(140.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(button_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(280.0));
            let w_clear = weak.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(default_label.clone())
                        .checked(active_family.is_none())
                        .on_click(move |_, _, app| {
                            let _ = w_clear.update(app, |view, cx| {
                                set_style_font_family(view, target, String::new());
                                cx.notify();
                            });
                        }),
                )
                .separator();
            for family in families.iter() {
                let w = weak.clone();
                let fam = family.clone();
                let checked = active_family
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(family));
                menu = menu.item(
                    PopupMenuItem::new(family.clone())
                        .checked(checked)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                set_style_font_family(view, target, fam.clone());
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

pub(super) fn build_style_color_picker(
    target: StyleDialogTarget,
    current_hex: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_more = weak;
    let initial = current_hex.to_owned();
    render_dialog_color_selector(
        target.color_picker_id(),
        current_hex,
        text_color_swatches(),
        cat,
        move |hex, _, app| {
            let _ = w_sel.update(app, |view, cx| {
                match target {
                    StyleDialogTarget::New => view.dialog_host.new_style.color_hex = hex,
                    StyleDialogTarget::Modify => view.dialog_host.modify_style.color_hex = hex,
                }
                cx.notify();
            });
        },
        move |window, app| {
            let init = initial.clone();
            let _ = w_more.update(app, |view, cx| {
                let ret = target.return_dialog();
                view.dialog_host.pending_preserve_dialog = Some(ret);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ret,
                        field_key: target.color_field_key(),
                    },
                    Some(init),
                    window,
                    cx,
                );
            });
        },
        cx,
    )
}

pub(super) fn build_style_formatting_section(
    target: StyleDialogTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let (kind, font_family, bold, italic, color_hex, alignment) = match target {
        StyleDialogTarget::New => {
            let st = &host.new_style;
            (
                st.kind,
                st.font_family.as_str(),
                st.bold,
                st.italic,
                st.color_hex.as_str(),
                st.alignment.as_str(),
            )
        }
        StyleDialogTarget::Modify => {
            let st = &host.modify_style;
            (
                st.kind,
                st.font_family.as_str(),
                st.bold,
                st.italic,
                st.color_hex.as_str(),
                st.alignment.as_str(),
            )
        }
    };

    let mut rows = Vec::new();
    rows.push(form_grid_pair(
        compact_style_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            build_style_font_picker(
                target,
                font_family,
                ws.font_catalog.clone(),
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ),
        compact_style_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: target.size_key(),
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_b = weak.clone();
    let w_i = weak.clone();
    rows.push(compact_style_row(
        cat.translate("revisions.formattingDetails.color"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(build_style_color_picker(
                target,
                color_hex,
                weak.clone(),
                cat,
                cx,
            ))
            .child(
                option_pill_with_icon(
                    target.bold_id(),
                    IconName::Bold,
                    cat.translate("formattingBar.bold"),
                    bold,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_b.update(app, |v, cx| {
                        match target {
                            StyleDialogTarget::New => {
                                v.dialog_host.new_style.bold = !v.dialog_host.new_style.bold;
                            }
                            StyleDialogTarget::Modify => {
                                v.dialog_host.modify_style.bold = !v.dialog_host.modify_style.bold;
                            }
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    target.italic_id(),
                    IconName::Italic,
                    cat.translate("formattingBar.italic"),
                    italic,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_i.update(app, |v, cx| {
                        match target {
                            StyleDialogTarget::New => {
                                v.dialog_host.new_style.italic = !v.dialog_host.new_style.italic;
                            }
                            StyleDialogTarget::Modify => {
                                v.dialog_host.modify_style.italic =
                                    !v.dialog_host.modify_style.italic;
                            }
                        }
                        cx.notify();
                    });
                }),
            ),
        cx,
    ));

    if kind == StyleKind::Paragraph {
        let space_kind = StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: 2.0,
            min_pt: 0.0,
            max_pt: 1584.0,
        };
        rows.push(build_style_alignment_row(
            target.align_prefix(),
            alignment,
            target == StyleDialogTarget::New,
            weak.clone(),
            cat,
            cx,
        ));
        rows.push(form_grid_pair(
            compact_style_row(
                cat.translate("dialogs.paragraph.spaceBefore"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: target.before_key(),
                        kind: space_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 140.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            compact_style_row(
                cat.translate("dialogs.paragraph.spaceAfter"),
                render_numeric_stepper(
                    host,
                    weak,
                    NumericStepperConfig {
                        key: target.after_key(),
                        kind: space_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 140.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            cx,
        ));
    }

    rows
}

pub(super) fn build_new_style_kind_row(
    st: &NewStyleDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let kinds = [
        (
            StyleKind::Paragraph,
            cat.translate("stylesDialog.kindParagraph"),
        ),
        (
            StyleKind::Character,
            cat.translate("stylesDialog.kindCharacter"),
        ),
        (StyleKind::Table, cat.translate("stylesDialog.kindTable")),
    ];
    let w_k = weak.clone();
    let kind_dd = render_dropdown_selector(
        "ns-kind-dd",
        &kinds,
        st.kind,
        160.0,
        move |kind, _, app| {
            let _ = w_k.update(app, |view, cx| {
                let styles = list_styles(view.state.session.package());
                view.dialog_host.new_style.kind = kind;
                view.dialog_host.new_style.available_parents =
                    collect_parent_candidates(&styles, kind, None);
                cx.notify();
            });
        },
        cx,
    );
    let w_q = weak;
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div().flex_1().min_w_0().child(compact_style_row(
            cat.translate("stylesDialog.styleType"),
            kind_dd,
            cx,
        )))
        .child(div().flex_shrink_0().child(render_checkbox_line(
            "ns-qfmt",
            cat.translate("stylesDialog.quickStyle"),
            st.quick_style,
            move |v, _, app| {
                let _ = w_q.update(app, |view, cx| {
                    view.dialog_host.new_style.quick_style = *v;
                    cx.notify();
                });
            },
        )))
        .into_any_element()
}
