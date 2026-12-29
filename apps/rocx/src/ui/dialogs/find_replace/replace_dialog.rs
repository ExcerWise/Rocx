use super::*;

/// Cycles a tri-state formatting toggle across `Any -> On -> Off (crossed out) -> Any`.
#[must_use]
pub(in super::super) const fn cycle_tristate(current: Option<bool>) -> Option<bool> {
    match current {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    }
}

pub(super) fn tristate_tooltip(
    field: FormatBoolField,
    state: Option<bool>,
    cat: &Catalog,
) -> String {
    let field_label = cat.translate(field.label_key());
    let state_key = match state {
        None => "findReplace.triAny",
        Some(true) => "findReplace.triOn",
        Some(false) => "findReplace.triOff",
    };
    format!("{field_label}: {}", cat.translate(state_key))
}

pub(super) const fn match_mode_wire(mode: FindMatchMode) -> &'static str {
    match mode {
        FindMatchMode::Literal => "literal",
        FindMatchMode::Regex => "regex",
        FindMatchMode::Wildcard => "wildcard",
    }
}

pub(super) const fn scope_wire(scope: FindScope) -> &'static str {
    match scope {
        FindScope::ActiveStory => "activeStory",
        FindScope::AllStories => "allStories",
        FindScope::Comments => "comments",
        FindScope::DocumentAndComments => "documentAndComments",
    }
}

pub(super) fn serialize_non_empty_spec<T: Serialize>(spec: &T) -> Option<Value> {
    let Value::Object(map) = serde_json::to_value(spec).ok()? else {
        return None;
    };
    let filtered: Map<String, Value> = map.into_iter().filter(|(_, val)| !val.is_null()).collect();
    if filtered.is_empty() {
        None
    } else {
        Some(Value::Object(filtered))
    }
}

pub(super) fn trimmed_non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

pub(super) fn parse_opt_font_size_pt_silent(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    eval_length_pt(trimmed, LengthUnit::Pt)
        .ok()
        .filter(|pt| pt.is_finite() && (1.0..=1638.0).contains(pt))
}

pub(super) fn parse_opt_color_silent(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("auto") {
        return Some("auto".to_owned());
    }
    super::super::color_picker::parse_hex_rgb(trimmed)
        .map(|(r, g, b)| super::super::color_picker::rgb_to_hex(r, g, b))
}

pub(super) fn parse_opt_font_size_pt(raw: &str, cat: &Catalog) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_bounded_length_pt(trimmed, LengthUnit::Pt, 1.0, 1638.0, cat).map(Some)
}

pub(super) fn parse_opt_color(raw: &str, cat: &Catalog) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    super::super::normalize_hex_or_auto(trimmed, true, cat)
}

pub(super) fn syntax_query_helpers(mode: FindMatchMode) -> &'static [&'static str] {
    match mode {
        FindMatchMode::Literal => &[],
        FindMatchMode::Regex => REGEX_QUERY_HELPERS,
        FindMatchMode::Wildcard => WILDCARD_QUERY_HELPERS,
    }
}

pub(super) fn syntax_replace_helper(mode: FindMatchMode) -> Option<&'static str> {
    match mode {
        FindMatchMode::Literal => None,
        FindMatchMode::Regex => Some("$1"),
        FindMatchMode::Wildcard => Some(r"\1"),
    }
}

pub(super) fn append_syntax_token(buf: &mut String, token: &str) {
    let normalized = if token == "(...)" { "()" } else { token };
    buf.push_str(normalized);
}

pub(super) fn same_find_match(a: &FindMatch, b: &FindMatch) -> bool {
    a.part_id == b.part_id
        && a.paragraph_id == b.paragraph_id
        && a.start_utf16 == b.start_utf16
        && a.end_utf16 == b.end_utf16
        && a.comment_id == b.comment_id
}

pub(super) fn collect_body_para_style_ids(
    elem: &OoxmlElement,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<(String, String)>,
) {
    if elem.kind == NodeKind::Paragraph
        && let Some(p_pr) = elem
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        && let Some(p_style) = p_pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
        && let Some(val) = p_style.wml_attr("val")
        && !val.is_empty()
        && seen.insert(val.to_owned())
    {
        out.push((val.to_owned(), val.to_owned()));
    }
    for child in &elem.children {
        if let OoxmlNode::Element(el) = child {
            collect_body_para_style_ids(el, seen, out);
        }
    }
}

pub(super) fn push_spec_chips(
    prefix: &str,
    src: &SpecChipSource<'_>,
    styles: &[(String, String)],
    cat: &Catalog,
    out: &mut Vec<String>,
) {
    push_bool_chip(
        prefix,
        src.bold,
        "formattingBar.bold",
        "revisions.formattingDetails.notBold",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.italic,
        "formattingBar.italic",
        "revisions.formattingDetails.notItalic",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.underline,
        "formattingBar.underline",
        "findReplace.notUnderlined",
        cat,
        out,
    );
    push_bool_chip(
        prefix,
        src.strike,
        "formattingBar.strikethrough",
        "revisions.formattingDetails.notStrike",
        cat,
        out,
    );
    if let Some(fam) = src.font_family {
        out.push(format!("{prefix}: {fam}"));
    }
    if let Some(sz) = src.font_size_pt {
        out.push(format!("{prefix}: {}", format_length(sz, LengthUnit::Pt)));
    }
    if let Some(col) = src.color_hex {
        let label = if col.eq_ignore_ascii_case("auto") {
            cat.translate("revisions.formattingDetails.auto")
        } else {
            format!("#{col}")
        };
        out.push(format!("{prefix}: {label}"));
    }
    if let Some(pid) = src.para_style_id {
        let display = styles
            .iter()
            .find(|(id, _)| id == pid)
            .map_or(pid, |(_, name)| name.as_str());
        out.push(format!("{prefix}: {display}"));
    }
    if let Some(pids) = src.para_style_ids {
        for pid in pids {
            if src.para_style_id == Some(pid.as_str()) {
                continue;
            }
            let display = styles
                .iter()
                .find(|(id, _)| id == pid)
                .map_or(pid.as_str(), |(_, name)| name.as_str());
            out.push(format!("{prefix}: {display}"));
        }
    }
}

pub(super) fn push_bool_chip(
    prefix: &str,
    val: Option<bool>,
    on_key: &str,
    off_key: &str,
    cat: &Catalog,
    out: &mut Vec<String>,
) {
    match val {
        Some(true) => out.push(format!("{prefix}: {}", cat.translate(on_key))),
        Some(false) => out.push(format!("{prefix}: {}", cat.translate(off_key))),
        None => {}
    }
}

pub(crate) fn sync_find_dialog_hit_in_workspace(
    view: &mut AppWorkspaceView,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if let Some(hit) = view.dialog_host.find_replace.current_match().cloned() {
        if let Some(cid) = hit.comment_id.as_deref() {
            view.select_comment_and_open_pane(cid, cx);
            return;
        }
        if let Some(layout) = view.state.session.cached_layout().cloned()
            && let Ok(rects) = view.state.session.selection_rects()
            && let Some(first) = rects.first()
        {
            view.scroll_to_page_index(&layout, first.page_index);
        }
    }
}

pub(super) fn build_history_input_row(
    spec: HistoryInputSpec<'_>,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let input = div()
        .flex_1()
        .min_w_0()
        .child(super::super::input_control_full_width(
            &ws.dialog_host,
            spec.input_key,
        ));
    let recent_tip = cat.translate("dialogs.insertSymbol.recentHeading");
    let trigger = Button::new(gpui_kit::SharedString::from(spec.dropdown_id))
        .outline()
        .h(gpui_kit::rems(2.45))
        .px_2()
        .flex_shrink_0()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .tooltip(recent_tip);

    let dropdown = if spec.entries.is_empty() {
        trigger.disabled(true).into_any_element()
    } else {
        let items = spec.entries.to_vec();
        let current = spec.current_value.to_owned();
        let input_key = spec.input_key;
        let target = spec.target;
        trigger
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
                let max_h = super::super::dropdown_scroll_max_height(items.len());
                let right_pad = super::super::dropdown_item_right_padding(items.len());
                if let Some(cap) = max_h {
                    menu = menu.scrollable(true).max_h(px(cap));
                }
                for entry in items.iter().cloned() {
                    let w = weak.clone();
                    let checked = current == entry;
                    let next_val = entry.clone();
                    let target = target.clone();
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
                        let _ = w.update(app, |view, cx| {
                            match &target {
                                HistoryTarget::Edition(slot, field) => view
                                    .dialog_host
                                    .edition_action_state_mut(*slot)
                                    .set_value(field, next_val.clone()),
                                HistoryTarget::Replace => {
                                    view.dialog_host.find_replace.replace_text = next_val.clone();
                                }
                                HistoryTarget::Find => {
                                    view.dialog_host.find_replace.find_text = next_val.clone();
                                    view.dialog_host.find_replace.invalidate_matches();
                                }
                            }
                            view.dialog_host
                                .set_input_text(input_key, &next_val, window, cx);
                            cx.notify();
                        });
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
        .child(input)
        .child(dropdown)
        .into_any_element()
}

pub(in super::super) fn build_find_replace_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.find_replace;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.push(build_mode_tabs(
        st.replace_mode,
        st.status_message.as_deref(),
        weak.clone(),
        cat,
        cx,
    ));
    let mut tab_body = Vec::new();
    tab_body.extend(error_banner(st.error_message.as_deref(), cx));
    tab_body.push(form_row(
        cat.translate("findReplace.findWhat"),
        build_history_input_row(
            HistoryInputSpec {
                input_key: "find.query",
                dropdown_id: "fr-find-history-dd".to_owned(),
                entries: &ws.state.settings.recent_find_queries,
                current_value: &st.find_text,
                target: HistoryTarget::Find,
            },
            ws,
            weak.clone(),
            cat,
            cx,
        ),
        cx,
    ));
    if let Some(strip) = build_query_syntax_strip(st.match_mode, weak.clone(), cat, cx) {
        tab_body.push(strip);
    }
    if st.replace_mode {
        tab_body.push(form_row(
            cat.translate("findReplace.replaceWith"),
            build_history_input_row(
                HistoryInputSpec {
                    input_key: "find.replace",
                    dropdown_id: "fr-rep-history-dd".to_owned(),
                    entries: &ws.state.settings.recent_replace_values,
                    current_value: &st.replace_text,
                    target: HistoryTarget::Replace,
                },
                ws,
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ));
        if let Some(strip) = build_replace_syntax_strip(st.match_mode, weak.clone(), cat, cx) {
            tab_body.push(strip);
        }
    }

    let show_comments_scope = ws
        .state
        .chrome
        .feature_visibility
        .is_enabled(crate::feature_groups::FeatureGroup::Reviewing);
    let (effective_scope, visible_scopes) =
        effective_find_scope_and_options(st.scope, show_comments_scope);
    tab_body.push(build_match_mode_row(st.match_mode, weak.clone(), cat, cx));
    tab_body.push(build_option_checkboxes(st, weak.clone(), cat, cx));
    tab_body.push(build_scope_row(
        effective_scope,
        &visible_scopes,
        weak.clone(),
        cat,
        cx,
    ));
    if show_comments_scope
        && matches!(
            effective_scope,
            FindScope::Comments | FindScope::DocumentAndComments
        )
    {
        tab_body.push(form_row(
            cat.translate("findReplace.commentAuthor"),
            input_control(host, "find.comment_author", 260.0),
            cx,
        ));
    }

    tab_body.push(build_format_toggle_header(st, weak.clone(), cat, cx));
    let chips = st.format_summary_chips(cat);
    if !chips.is_empty() {
        tab_body.push(build_format_chips_row(&chips, cx));
    }
    if st.show_format_options {
        let find_section = build_format_spec_section(FormatTarget::Find, ws, weak.clone(), cat, cx);
        if st.replace_mode {
            let replace_section =
                build_format_spec_section(FormatTarget::Replace, ws, weak.clone(), cat, cx);
            tab_body.push(form_grid_pair(find_section, replace_section, cx));
        } else {
            tab_body.push(find_section);
        }
    }
    let scroll_panel = div()
        .id("fr-tab-scroll-panel")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pl(px(3.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .child(v_flex().w_full().min_w_0().gap_1p5().children(tab_body))
        .into_any_element();
    body.push(scroll_panel);
    body.push(build_find_replace_action_row(
        st.replace_mode,
        weak.clone(),
        cat,
        cx,
    ));

    let footer = super::super::dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(super) fn build_mode_tabs(
    replace_mode: bool,
    status_message: Option<&str>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_find = weak.clone();
    let w_rep = weak;
    let tabs = h_flex()
        .flex_row_dir(cx)
        .gap_2p5()
        .child(
            option_pill_with_icon(
                "fr-tab-find",
                IconName::Search,
                cat.translate("findReplace.findTab"),
                !replace_mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_find.update(app, |view, cx| {
                    view.dialog_host.find_replace.replace_mode = false;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "fr-tab-rep",
                IconName::Replace,
                cat.translate("findReplace.replaceTab"),
                replace_mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_rep.update(app, |view, cx| {
                    view.dialog_host.find_replace.replace_mode = true;
                    cx.notify();
                });
            }),
        );
    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(tabs);
    if let Some(msg) = status_message {
        row = row.child(
            div()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(msg.to_owned()),
        );
    }
    row.into_any_element()
}

pub(super) fn build_query_syntax_strip(
    mode: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = syntax_query_helpers(mode);
    if tokens.is_empty() {
        return None;
    }
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, &tok) in tokens.iter().enumerate() {
        let w = weak.clone();
        row = row.child(
            Button::new(SharedString::from(format!("fr-syn-q-{idx}")))
                .xsmall()
                .outline()
                .label(tok)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.find_replace.insert_query_token(tok);
                        let next = view.dialog_host.find_replace.find_text.clone();
                        view.dialog_host
                            .set_input_text("find.query", &next, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    Some(form_row(
        cat.translate("findReplace.syntaxHelpers"),
        row,
        cx,
    ))
}

pub(super) fn build_replace_syntax_strip(
    mode: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Option<AnyElement> {
    let tok = syntax_replace_helper(mode)?;
    let row = h_flex().flex_row_dir(cx).gap_1p5().child(
        Button::new("fr-syn-rep-0")
            .xsmall()
            .outline()
            .label(tok)
            .on_click(move |_, window, app| {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.find_replace.insert_replace_token(tok);
                    let next = view.dialog_host.find_replace.replace_text.clone();
                    view.dialog_host
                        .set_input_text("find.replace", &next, window, cx);
                    cx.notify();
                });
            }),
    );
    Some(form_row(
        cat.translate("findReplace.syntaxHelpers"),
        row,
        cx,
    ))
}

pub(super) fn build_match_mode_row(
    active: FindMatchMode,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            "fr-mode-lit",
            FindMatchMode::Literal,
            "findReplace.matchModeLiteral",
        ),
        (
            "fr-mode-re",
            FindMatchMode::Regex,
            "findReplace.matchModeRegex",
        ),
        (
            "fr-mode-wc",
            FindMatchMode::Wildcard,
            "findReplace.matchModeWildcard",
        ),
    ];
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1p5();
    for (id, mode, key) in items {
        let w = weak.clone();
        row = row.child(
            option_pill_with_icon(
                id,
                find_match_mode_icon(mode),
                cat.translate(key),
                active == mode,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.find_replace.set_match_mode(mode);
                    cx.notify();
                });
            }),
        );
    }
    let w_help = weak;
    let help_tip = cat.translate("regexHelp.buttonTooltip");
    row = row.child(
        Button::new("fr-regex-help")
            .outline()
            .xsmall()
            .compact()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(help_tip.clone())
            .accessibility_label(help_tip)
            .on_click(move |_, window, app| {
                let _ = w_help.update(app, |view, cx| {
                    view.open_regex_help_window(
                        crate::ui::regex_help::RegexHelpContext::FindReplace,
                        window,
                        cx,
                    );
                });
            }),
    );
    form_row(cat.translate("findReplace.matchMode"), row, cx)
}

pub(super) fn build_option_checkboxes(
    st: &FindReplaceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_mc = weak.clone();
    let w_ww = weak.clone();
    let w_wrap = weak;
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_3()
        .child(render_checkbox_line(
            "fr-mc",
            cat.translate("navigation.find.matchCase"),
            st.match_case,
            move |v, _, app| {
                let _ = w_mc.update(app, |view, cx| {
                    view.dialog_host.find_replace.match_case = *v;
                    view.dialog_host.find_replace.invalidate_matches();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "fr-ww",
            cat.translate("navigation.find.wholeWord"),
            st.whole_word,
            move |v, _, app| {
                let _ = w_ww.update(app, |view, cx| {
                    view.dialog_host.find_replace.whole_word = *v;
                    view.dialog_host.find_replace.invalidate_matches();
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "fr-wrap",
            cat.translate("findReplace.wrapAround"),
            st.wrap,
            move |v, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.find_replace.wrap = *v;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

pub(super) fn build_scope_row(
    active: FindScope,
    visible_scopes: &[FindScope],
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let scopes: Vec<(FindScope, String)> = visible_scopes
        .iter()
        .copied()
        .map(|s| {
            let key = match s {
                FindScope::ActiveStory => "findReplace.scopeActiveStory",
                FindScope::AllStories => "findReplace.scopeAllStories",
                FindScope::Comments => "findReplace.scopeComments",
                FindScope::DocumentAndComments => "findReplace.scopeDocumentAndComments",
            };
            (s, cat.translate(key))
        })
        .collect();
    let scope_dd = render_dropdown_selector(
        "fr-scope-dd",
        &scopes,
        active,
        220.0,
        move |scope, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.find_replace.set_scope(scope);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("findReplace.scope"), scope_dd, cx)
}
