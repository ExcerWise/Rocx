use super::*;

// --- XML/Tree Pre-fill Helpers ---

pub(super) fn tab_align_str(a: TabStopAlignment) -> &'static str {
    match a {
        TabStopAlignment::Left => "left",
        TabStopAlignment::Center => "center",
        TabStopAlignment::Right => "right",
        TabStopAlignment::Decimal => "decimal",
        TabStopAlignment::Bar => "bar",
        TabStopAlignment::Clear => "clear",
        TabStopAlignment::Num => "num",
    }
}

pub(super) fn tab_leader_str(l: TabStopLeader) -> &'static str {
    match l {
        TabStopLeader::None => "none",
        TabStopLeader::Dot => "dot",
        TabStopLeader::Hyphen => "hyphen",
        TabStopLeader::Underscore => "underscore",
        TabStopLeader::Heavy => "heavy",
        TabStopLeader::MiddleDot => "middleDot",
    }
}

pub(in super::super) fn find_body_sect_pr(doc_root: &OoxmlElement) -> Option<&OoxmlElement> {
    let body = if doc_root.is_wml("body") {
        Some(doc_root)
    } else {
        find_wml_child(doc_root, "body")
    }?;
    find_wml_child(body, "sectPr")
}

pub(in super::super) fn parse_attr_i32(el: &OoxmlElement, attr: &str) -> Option<i32> {
    el.wml_attr(attr).and_then(|s| s.parse::<i32>().ok())
}

pub(super) fn find_enclosing_table_and_cell(
    root: &OoxmlElement,
    para_id: rocx_contracts::NodeId,
) -> Option<(&OoxmlElement, Option<&OoxmlElement>)> {
    find_enclosing_table_walk(root, para_id, None, None, 0)
}

pub(super) fn find_enclosing_table_walk<'a>(
    el: &'a OoxmlElement,
    para_id: rocx_contracts::NodeId,
    cur_tbl: Option<&'a OoxmlElement>,
    cur_cell: Option<&'a OoxmlElement>,
    depth: usize,
) -> Option<(&'a OoxmlElement, Option<&'a OoxmlElement>)> {
    if depth > 64 {
        return None;
    }
    if el.id == para_id {
        return cur_tbl.map(|t| (t, cur_cell));
    }
    let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
        Some(el)
    } else {
        cur_tbl
    };
    let next_cell = if el.kind == NodeKind::TableCell || el.is_wml("tc") {
        Some(el)
    } else {
        cur_cell
    };
    for child in &el.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(hit) =
                find_enclosing_table_walk(ce, para_id, next_tbl, next_cell, depth + 1)
        {
            return Some(hit);
        }
    }
    None
}

pub(super) fn read_table_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .filter_map(|e| parse_attr_i32(e, "w"))
        .collect()
}

pub(super) fn first_table_row_is_header(tbl: &OoxmlElement) -> bool {
    let Some(first_row) = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
    else {
        return false;
    };
    find_wml_child(first_row, "trPr").is_some_and(|pr| find_wml_child(pr, "tblHeader").is_some())
}

pub(super) fn build_table_border_edges(
    scope: TableBorderScope,
    style: &str,
    width_eighths: u32,
    color: &str,
) -> Vec<Value> {
    let active: &[&str] = match scope {
        TableBorderScope::All => &["top", "left", "bottom", "right", "insideH", "insideV"],
        TableBorderScope::Outside => &["top", "left", "bottom", "right"],
        TableBorderScope::None | TableBorderScope::Keep => &[],
    };
    let all_edges = ["top", "left", "bottom", "right", "insideH", "insideV"];
    all_edges
        .iter()
        .map(|edge| {
            let val = if active.contains(edge) { style } else { "none" };
            json!({
                "edge": edge,
                "val": val,
                "sizeEighthsPt": width_eighths,
                "spacePt": 0,
                "color": color,
            })
        })
        .collect()
}

pub(super) fn read_drawing_details(
    drawing: &OoxmlElement,
    part: &OoxmlPart,
    pkg: &OoxmlPackage,
    out: &mut ImageDialogState,
) {
    out.decorative = read_drawing_decorative(drawing);
    let mut stack = vec![drawing];
    let mut anchor_behind_doc = false;
    while let Some(el) = stack.pop() {
        match el.local_name.as_ref() {
            "anchor" => {
                anchor_behind_doc = matches!(
                    el.attr(&XmlNamespace::None, "behindDoc"),
                    Some("1" | "true")
                );
                if out.wrap_mode == "inline" {
                    out.wrap_mode = "square".to_owned();
                }
            }
            "wrapNone" => {
                out.wrap_mode = if anchor_behind_doc {
                    "behindText".to_owned()
                } else {
                    "none".to_owned()
                };
            }
            "wrapSquare" => out.wrap_mode = "square".to_owned(),
            "wrapTight" => out.wrap_mode = "tight".to_owned(),
            "wrapThrough" => out.wrap_mode = "through".to_owned(),
            "wrapTopAndBottom" => out.wrap_mode = "topAndBottom".to_owned(),
            "extent" => read_extent(el, out),
            "docPr" => {
                out.alt_text = el
                    .attr(&XmlNamespace::None, "descr")
                    .unwrap_or("")
                    .to_owned();
                out.title = el
                    .attr(&XmlNamespace::None, "title")
                    .unwrap_or("")
                    .to_owned();
            }
            "hlinkClick" if el.namespace == XmlNamespace::DrawingMl => {
                if let Some(rid) = el.attr(&XmlNamespace::Rels, "id")
                    && let Some(rel) = pkg.relationships().find_by_id(Some(&part.part_id), rid)
                    && rel.rel_type == REL_TYPE_HYPERLINK
                    && resolve_safe_click_link(&rel.raw_target).is_some()
                {
                    out.hyperlink = rel.raw_target.clone();
                }
            }
            "srcRect" => {
                out.crop_left_pct_text = crop_pct_str(el, "l");
                out.crop_top_pct_text = crop_pct_str(el, "t");
                out.crop_right_pct_text = crop_pct_str(el, "r");
                out.crop_bottom_pct_text = crop_pct_str(el, "b");
            }
            "xfrm" => {
                if let Some(rot) = el
                    .attr(&XmlNamespace::None, "rot")
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    out.rotation_deg_text = format_angle_deg(rot / 60_000.0);
                }
                out.flip_h = el.attr(&XmlNamespace::None, "flipH") == Some("1");
                out.flip_v = el.attr(&XmlNamespace::None, "flipV") == Some("1");
            }
            _ => {}
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

pub(super) fn read_extent(el: &OoxmlElement, out: &mut ImageDialogState) {
    let cx_emu = el
        .attr(&XmlNamespace::None, "cx")
        .and_then(|s| s.parse::<f64>().ok());
    let cy_emu = el
        .attr(&XmlNamespace::None, "cy")
        .and_then(|s| s.parse::<f64>().ok());
    if let (Some(cx_v), Some(cy_v)) = (cx_emu, cy_emu)
        && cy_v > 0.0
    {
        let u = out.unit.to_length_unit();
        out.width_pt_text = format_length(cx_v / EMU_PER_PT, u);
        out.height_pt_text = format_length(cy_v / EMU_PER_PT, u);
        out.aspect_ratio = cx_v / cy_v;
    }
}

pub(super) fn crop_pct_str(el: &OoxmlElement, attr: &str) -> String {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or_else(
            || "0%".to_owned(),
            |v| format_percent((v / 1000.0).clamp(0.0, 99.0)),
        )
}

pub(super) fn selected_paragraph_snippet(session: &EditorSession) -> String {
    let ordered = session.ordered_selection();
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return String::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return String::new();
    };
    let full = rocx_store::project_final_paragraph_text(para);
    if ordered.start.paragraph_id != ordered.end.paragraph_id
        || ordered.start.utf16_offset >= ordered.end.utf16_offset
    {
        return String::new();
    }
    let utf16: Vec<u16> = full.encode_utf16().collect();
    let s = (ordered.start.utf16_offset as usize).min(utf16.len());
    let e = (ordered.end.utf16_offset as usize).min(utf16.len());
    String::from_utf16_lossy(&utf16[s..e])
}

pub(super) fn collect_document_bookmarks(session: &EditorSession) -> Vec<String> {
    let mut names = BTreeSet::new();
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return Vec::new();
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if (el.kind == NodeKind::BookmarkStart || el.is_wml("bookmarkStart"))
            && let Some(name) = el.wml_attr("name")
            && !name.starts_with('_')
        {
            names.insert(name.to_owned());
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    names.into_iter().collect()
}

pub(super) fn non_empty_owned(raw: &str) -> Option<String> {
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_owned())
    }
}

pub(super) fn insert_opt_or_null_str(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    val: &str,
    null_if_empty: bool,
) {
    if !val.is_empty() {
        map.insert(key.to_owned(), Value::String(val.to_owned()));
    } else if null_if_empty {
        map.insert(key.to_owned(), Value::Null);
    }
}

pub(super) fn parse_opt_finite_f64(raw: &str, label: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("Invalid {label} number: {trimmed}"))?;
    Ok(Some(val))
}

pub(super) fn parse_opt_tab_index(raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<u32>()
        .map_err(|_| format!("Invalid tab index: {trimmed}"))?;
    Ok(Some(val))
}

pub(super) fn validation_rule_to_json(rule: &FormValidationRule) -> Value {
    match rule {
        FormValidationRule::None => json!("none"),
        FormValidationRule::Email => json!("email"),
        FormValidationRule::Phone => json!("phone"),
        FormValidationRule::PostalCode(c) => json!({"rule":"zipCode","country":c.details().0}),
        FormValidationRule::ZipCode => json!("zipCode"),
        FormValidationRule::NumberRange { min, max } => {
            json!({ "rule": "numberRange", "min": min, "max": max })
        }
        FormValidationRule::Regex { pattern, message } => {
            json!({ "rule": "regex", "pattern": pattern, "message": message })
        }
    }
}

pub(in super::super) fn build_content_control_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.content_control;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    form_items.push(build_cc_kind_selector(st, weak.clone(), cat, cx));
    build_cc_metadata_fields(st, host, weak.clone(), cat, cx, &mut form_items);
    build_cc_kind_options(st, host, weak.clone(), cat, cx, &mut form_items);
    build_cc_validation_section(st, host, weak.clone(), cat, cx, &mut form_items);
    body.push(scrollable_dialog_body("cc-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.content_control.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.content_control.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_cc_kind_selector(
    st: &ContentControlDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options: Vec<(ContentControlDialogKind, String)> = ContentControlDialogKind::ALL
        .iter()
        .map(|&kind| (kind, cat.translate(kind.label_key())))
        .collect();
    let dd = render_dropdown_selector(
        "cc-kind-dd",
        &options,
        st.kind,
        220.0,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.content_control.kind = kind;
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.contentControl.kind"), dd, cx)
}

pub(super) fn build_cc_metadata_fields(
    st: &ContentControlDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.alias"),
            input_control(host, "cc.alias", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.tag"),
            input_control(host, "cc.tag", 250.0),
            cx,
        ),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.placeholderText"),
            input_control(host, "cc.placeholder", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.tabIndex"),
            input_control(host, "cc.tab_index", 250.0),
            cx,
        ),
        cx,
    ));
    let lock_opts: Vec<(ContentControlLock, String)> = CONTENT_CONTROL_LOCKS
        .iter()
        .map(|&(lock_val, _, key)| (lock_val, cat.translate(key)))
        .collect();
    let w_lock = weak.clone();
    let lock_radio = render_radio_selector(
        "cc-lock-radio",
        &lock_opts,
        st.lock,
        true,
        move |lock_val, _, app| {
            let _ = w_lock.update(app, |view, cx| {
                view.dialog_host.content_control.lock = lock_val;
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.contentControl.lock"),
        lock_radio,
        cx,
    ));
}

pub(super) fn build_cc_kind_options(
    st: &ContentControlDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    match st.kind {
        ContentControlDialogKind::Checkbox => {
            let w = weak;
            body.push(render_checkbox_line(
                "cc-checked-initial",
                cat.translate("dialogs.contentControl.checkboxInitial"),
                st.checked,
                move |checked, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.content_control.checked = *checked;
                        cx.notify();
                    });
                },
            ));
        }
        ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox => {
            build_cc_list_editor(st, host, weak, cat, cx, body);
        }
        ContentControlDialogKind::Date => {
            build_cc_date_options(host, weak, cat, cx, body);
        }
        ContentControlDialogKind::Picture => {
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.picturePath"),
                    input_control(host, "cc.picture_path", 250.0),
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.pictureAlt"),
                    input_control(host, "cc.picture_alt", 250.0),
                    cx,
                ),
                cx,
            ));
        }
        ContentControlDialogKind::PlainText | ContentControlDialogKind::RichText => {}
    }
}

pub(super) fn build_cc_list_editor(
    st: &ContentControlDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.contentControl.listItems"),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.itemDisplay"),
            input_control(host, "cc.item_display", 220.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.itemValue"),
            input_control(host, "cc.item_value", 220.0),
            cx,
        ),
        cx,
    ));
    body.push(build_cc_list_buttons(
        weak.clone(),
        cc_list_update_button_enabled(st),
        cat,
        cx,
    ));

    let mut list_box = v_flex()
        .w_full()
        .gap_1()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .max_h(px(120.0))
        .overflow_y_scrollbar();
    for (idx, item) in st.items.iter().enumerate() {
        let selected = st.selected_item == Some(idx);
        let w = weak.clone();
        let label = format!("{}  ({})", item.display_text, item.value);
        list_box = list_box.child(
            div()
                .id(SharedString::from(format!("cc-item-row-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(cx.theme().accent))
                .text_xs()
                .child(label)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.content_control.selected_item = Some(idx);
                        view.dialog_host
                            .content_control
                            .sync_item_inputs_from_selection();
                        let disp = view.dialog_host.content_control.item_display_input.clone();
                        let val = view.dialog_host.content_control.item_value_input.clone();
                        view.dialog_host
                            .set_input_text("cc.item_display", &disp, window, cx);
                        view.dialog_host
                            .set_input_text("cc.item_value", &val, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    body.push(
        div()
            .w_full()
            .max_h(px(120.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_sm()
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(list_box)
            .into_any_element(),
    );
}

pub(crate) fn cc_list_update_button_enabled(st: &ContentControlDialogState) -> bool {
    st.selected_item.is_some_and(|idx| idx < st.items.len())
}

pub(super) fn build_cc_list_buttons(
    weak: WeakEntity<AppWorkspaceView>,
    has_selected_item: bool,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_add = weak.clone();
    let w_upd = weak.clone();
    let w_rm = weak.clone();
    let w_up = weak.clone();
    let w_dn = weak;
    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .child(
            Button::new("cc-item-add")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.contentControl.addItem"))
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        if view.dialog_host.content_control.append_new_item() {
                            view.dialog_host
                                .set_input_text("cc.item_display", "", window, cx);
                            view.dialog_host
                                .set_input_text("cc.item_value", "", window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-update")
                .outline()
                .xsmall()
                .disabled(!has_selected_item)
                .label(cat.translate("dialogs.contentControl.updateItem"))
                .on_click(move |_, window, app| {
                    let _ = w_upd.update(app, |view, cx| {
                        if view.dialog_host.content_control.add_or_update_item() {
                            view.dialog_host
                                .content_control
                                .sync_item_inputs_from_selection();
                            let disp = view.dialog_host.content_control.item_display_input.clone();
                            let val = view.dialog_host.content_control.item_value_input.clone();
                            view.dialog_host
                                .set_input_text("cc.item_display", &disp, window, cx);
                            view.dialog_host
                                .set_input_text("cc.item_value", &val, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-remove")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::Trash))
                .label(cat.translate("dialogs.contentControl.removeItem"))
                .on_click(move |_, window, app| {
                    let _ = w_rm.update(app, |view, cx| {
                        view.dialog_host.content_control.remove_selected_item();
                        let disp = view.dialog_host.content_control.item_display_input.clone();
                        let val = view.dialog_host.content_control.item_value_input.clone();
                        view.dialog_host
                            .set_input_text("cc.item_display", &disp, window, cx);
                        view.dialog_host
                            .set_input_text("cc.item_value", &val, window, cx);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-up")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::ArrowUp))
                .on_click(move |_, _, app| {
                    let _ = w_up.update(app, |view, cx| {
                        view.dialog_host.content_control.move_selected_item(-1);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("cc-item-down")
                .outline()
                .xsmall()
                .icon(lucide_15_icon(IconName::ArrowDown))
                .on_click(move |_, _, app| {
                    let _ = w_dn.update(app, |view, cx| {
                        view.dialog_host.content_control.move_selected_item(1);
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

pub(super) fn build_cc_date_options(
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.contentControl.dateFormat"),
            input_control(host, "cc.date_format", 250.0),
            cx,
        ),
        form_row(
            cat.translate("dialogs.contentControl.dateLocale"),
            input_control(host, "cc.date_locale", 180.0),
            cx,
        ),
        cx,
    ));
    let current = &host.content_control.date_format;
    let labels: Vec<String> = CONTENT_CONTROL_DATE_FORMAT_PRESETS
        .iter()
        .map(|&preset| preset.to_owned())
        .collect();
    let selected_idx = CONTENT_CONTROL_DATE_FORMAT_PRESETS
        .iter()
        .position(|&preset| preset == current);
    let w_preset = weak.clone();
    let preset_dd = render_dropdown_index_selector(
        "cc-date-fmt-dd",
        &labels,
        selected_idx,
        200.0,
        move |idx, window, app| {
            if let Some(&preset) = CONTENT_CONTROL_DATE_FORMAT_PRESETS.get(idx) {
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.content_control.date_format = preset.to_owned();
                    view.dialog_host
                        .set_input_text("cc.date_format", preset, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .child(preset_dd)
            .into_any_element(),
    );
}

pub(super) fn build_cc_validation_section(
    st: &ContentControlDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.contentControl.validationRule"),
        cx,
    ));
    let w_req = weak.clone();
    body.push(render_checkbox_line(
        "cc-required",
        cat.translate("dialogs.contentControl.required"),
        st.required,
        move |checked, _, app| {
            let _ = w_req.update(app, |view, cx| {
                view.dialog_host.content_control.required = *checked;
                cx.notify();
            });
        },
    ));
    let rule_opts: Vec<(ContentControlValidationKind, String)> = ContentControlValidationKind::ALL
        .iter()
        .map(|&rule| (rule, cat.translate(rule.label_key())))
        .collect();
    let w_rule = weak.clone();
    let rule_dd = render_dropdown_selector(
        "cc-rule-dd",
        &rule_opts,
        st.validation_kind,
        220.0,
        move |rule, window, app| {
            let _ = w_rule.update(app, |view, cx| {
                view.dialog_host.content_control.validation_kind = rule;
                if let Some(input) = view.dialog_host.inputs.get("cc.sample") {
                    let example = view
                        .dialog_host
                        .content_control
                        .postal_country
                        .filter(|_| rule == ContentControlValidationKind::ZipCode)
                        .map_or("", |c| c.details().3);
                    input.update(cx, |field, cx| field.set_placeholder(example, window, cx));
                }
                view.dialog_host.content_control.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.contentControl.ruleType"),
        rule_dd,
        cx,
    ));
    match st.validation_kind {
        ContentControlValidationKind::ZipCode => {
            let mut countries = vec![(None, cat.translate("dialogs.contentControl.international"))];
            for country in rocx_contracts::PostalCountry::ALL {
                let (code, _, _, example) = country.details();
                let name = cat.translate(&format!("dialogs.contentControl.postal.{code}"));
                countries.push((Some(country), format!("{name} ({code})  {example}")));
            }
            let w_country = weak.clone();
            let selector = render_dropdown_selector(
                "cc-country-dd",
                &countries,
                st.postal_country,
                280.0,
                move |country, window, app| {
                    let _ = w_country.update(app, |view, cx| {
                        let host = &mut view.dialog_host;
                        host.content_control.postal_country = country;
                        host.content_control.validation_error = None;
                        if let Some(input) = host.inputs.get("cc.sample") {
                            let example = country.map_or("", |c| c.details().3);
                            input
                                .update(cx, |field, cx| field.set_placeholder(example, window, cx));
                        }
                        if let Some(c) = country {
                            let sample = c.format(&host.content_control.sample_value);
                            host.content_control.sample_value = sample.clone();
                            host.set_input_text("cc.sample", &sample, window, cx);
                        }
                        cx.notify();
                    });
                },
                cx,
            );
            body.push(form_row(
                cat.translate("dialogs.contentControl.postalCountry"),
                selector,
                cx,
            ));
        }
        ContentControlValidationKind::NumberRange => {
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.valMin"),
                    input_control(host, "cc.val_min", 180.0),
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.valMax"),
                    input_control(host, "cc.val_max", 180.0),
                    cx,
                ),
                cx,
            ));
        }
        ContentControlValidationKind::Regex => {
            let w_help = weak.clone();
            let help_tip = cat.translate("regexHelp.buttonTooltip");
            let pattern_with_help = h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(input_control(host, "cc.val_pattern", 210.0))
                .child(
                    Button::new("cc-regex-help")
                        .outline()
                        .xsmall()
                        .compact()
                        .icon(lucide_15_icon(IconName::CircleQuestionMark))
                        .tooltip(help_tip.clone())
                        .accessibility_label(help_tip)
                        .on_click(move |_, window, app| {
                            let _ = w_help.update(app, |view, cx| {
                                view.open_regex_help_window(
                                    crate::ui::regex_help::RegexHelpContext::FormValidation,
                                    window,
                                    cx,
                                );
                            });
                        }),
                );
            body.push(form_grid_pair(
                form_row(
                    cat.translate("dialogs.contentControl.rulePattern"),
                    pattern_with_help,
                    cx,
                ),
                form_row(
                    cat.translate("dialogs.contentControl.ruleMessage"),
                    input_control(host, "cc.val_message", 240.0),
                    cx,
                ),
                cx,
            ));
        }
        _ => {}
    }
    body.push(form_row(
        cat.translate("dialogs.contentControl.sampleValue"),
        input_control(host, "cc.sample", 280.0),
        cx,
    ));
    if st.validation_kind != ContentControlValidationKind::None {
        if let Some(err) = st.live_validation_error() {
            let message = if st.validation_kind == ContentControlValidationKind::ZipCode
                && let Some(c) = st.postal_country
                && !st.sample_value.trim().is_empty()
            {
                format!(
                    "{} · {}",
                    cat.translate("dialogs.contentControl.postalExample"),
                    c.details().3
                )
            } else {
                err
            };
            body.extend(error_banner(Some(message.as_str()), cx));
        } else {
            body.extend(info_banner(
                Some(&cat.translate("dialogs.contentControl.previewValid")),
                cx,
            ));
        }
    }
}
