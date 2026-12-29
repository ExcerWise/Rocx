use super::*;

pub(super) fn find_prop<'a>(
    props: &'a [OoxmlProperty],
    local_name: &str,
) -> Option<&'a OoxmlProperty> {
    props.iter().find(|p| p.local_name == local_name)
}

pub(super) fn prop_toggle_on(props: &[OoxmlProperty], local_name: &str) -> bool {
    find_prop(props, local_name).is_some_and(|p| {
        p.attributes
            .get("val")
            .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
    })
}

pub(super) fn format_twips_to_unit_str(twips: f64, unit: LengthUnit) -> String {
    format_length(twips / 20.0, unit)
}

pub(super) fn parse_font_ext_from_r_pr(r_pr: &[OoxmlProperty]) -> StyleFontExtDraft {
    let mut font = StyleFontExtDraft::default();
    if let Some(u) = find_prop(r_pr, "u") {
        font.underline = u
            .attributes
            .get("val")
            .cloned()
            .unwrap_or_else(|| "single".to_owned());
        font.underline_color = u
            .attributes
            .get("color")
            .cloned()
            .unwrap_or_else(|| "auto".to_owned());
    }
    font.strike = prop_toggle_on(r_pr, "strike");
    font.double_strike = prop_toggle_on(r_pr, "dstrike");
    font.caps = prop_toggle_on(r_pr, "caps");
    font.small_caps = prop_toggle_on(r_pr, "smallCaps");
    if let Some(va) = find_prop(r_pr, "vertAlign").and_then(|p| p.attributes.get("val")) {
        font.subscript = va == "subscript";
        font.superscript = va == "superscript";
    }
    font.hidden = prop_toggle_on(r_pr, "vanish");
    if let Some(hl) = find_prop(r_pr, "highlight").and_then(|p| p.attributes.get("val")) {
        font.highlight = hl.clone();
    }
    if let Some(sp) = find_prop(r_pr, "spacing")
        && let Some(val) = sp.attributes.get("val").and_then(|v| v.parse::<f64>().ok())
    {
        font.spacing_pt = format_length(val / 20.0, LengthUnit::Pt);
    }
    if let Some(w) = find_prop(r_pr, "w")
        && let Some(val) = w.attributes.get("val").and_then(|v| v.parse::<u32>().ok())
    {
        font.scale_pct = val.to_string();
    }
    if let Some(pos) = find_prop(r_pr, "position")
        && let Some(val) = pos
            .attributes
            .get("val")
            .and_then(|v| v.parse::<f64>().ok())
    {
        font.position_pt = format_length(val / 2.0, LengthUnit::Pt);
    }
    if let Some(k) = find_prop(r_pr, "kern")
        && let Some(val) = k.attributes.get("val").and_then(|v| v.parse::<f64>().ok())
    {
        font.kern_pt = format_length(val / 2.0, LengthUnit::Pt);
    }
    font
}

pub(super) fn parse_para_ext_from_p_pr(p_pr: &[OoxmlProperty]) -> StyleParagraphExtDraft {
    let mut para = StyleParagraphExtDraft::default();
    if let Some(ol) = find_prop(p_pr, "outlineLvl")
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.parse::<u8>().ok())
    {
        para.outline_level = (ol < 9).then_some(ol + 1);
    }
    para.bidi = prop_toggle_on(p_pr, "bidi");
    if let Some(sp) = find_prop(p_pr, "spacing") {
        let rule = sp
            .attributes
            .get("lineRule")
            .map(String::as_str)
            .unwrap_or("auto");
        if let Some(line_raw) = sp
            .attributes
            .get("line")
            .and_then(|v| v.parse::<f64>().ok())
        {
            if matches!(rule, "exact" | "atLeast") {
                para.line_rule = rule.to_owned();
                para.line_value_text = format_length(line_raw / 20.0, LengthUnit::Pt);
            } else {
                para.line_rule = "multiple".to_owned();
                para.line_value_text = format_num_trim(line_raw / 240.0);
            }
        }
    }
    if let Some(ind) = find_prop(p_pr, "ind") {
        if let Some(l) = ind
            .attributes
            .get("left")
            .and_then(|v| v.parse::<f64>().ok())
        {
            para.left_indent_pt = format_twips_to_unit_str(l, LengthUnit::Pt);
        }
        if let Some(r) = ind
            .attributes
            .get("right")
            .and_then(|v| v.parse::<f64>().ok())
        {
            para.right_indent_pt = format_twips_to_unit_str(r, LengthUnit::Pt);
        }
        if let Some(fl) = ind
            .attributes
            .get("firstLine")
            .and_then(|v| v.parse::<f64>().ok())
            && fl > 0.0
        {
            para.special_indent = "firstLine".to_owned();
            para.special_by_pt = format_twips_to_unit_str(fl, LengthUnit::Pt);
        } else if let Some(hg) = ind
            .attributes
            .get("hanging")
            .and_then(|v| v.parse::<f64>().ok())
            && hg > 0.0
        {
            para.special_indent = "hanging".to_owned();
            para.special_by_pt = format_twips_to_unit_str(hg, LengthUnit::Pt);
        }
    }
    para.contextual_spacing = prop_toggle_on(p_pr, "contextualSpacing");
    if find_prop(p_pr, "widowControl").is_some() {
        para.widow_control = prop_toggle_on(p_pr, "widowControl");
    }
    para.keep_next = prop_toggle_on(p_pr, "keepNext");
    para.keep_lines = prop_toggle_on(p_pr, "keepLines");
    para.page_break_before = prop_toggle_on(p_pr, "pageBreakBefore");
    para.suppress_auto_hyphens = prop_toggle_on(p_pr, "suppressAutoHyphens");
    para.suppress_line_numbers = prop_toggle_on(p_pr, "suppressLineNumbers");
    para
}

pub(super) fn parse_borders_from_def(def: &StyleDefinition) -> StyleBordersDraft {
    let mut b = StyleBordersDraft::default();
    for edge in &def.p_borders {
        let Some(parsed) = StyleBorderEdgeDraft::from_write(edge) else {
            continue;
        };
        match edge.edge {
            BorderEdgeName::Top => b.top = Some(parsed),
            BorderEdgeName::Bottom => b.bottom = Some(parsed),
            BorderEdgeName::Left => b.left = Some(parsed),
            BorderEdgeName::Right => b.right = Some(parsed),
            BorderEdgeName::Between => b.between = Some(parsed),
            BorderEdgeName::Bar => b.bar = Some(parsed),
        }
    }
    b.char_border = find_prop(&def.r_pr, "bdr").and_then(StyleBorderEdgeDraft::from_prop);
    if def.kind == StyleKind::Character {
        if let Some(fill) = find_prop(&def.r_pr, "shd")
            .and_then(|p| p.attributes.get("fill"))
            .filter(|v| v.as_str() != "auto")
        {
            b.shading_fill = fill.clone();
        }
    } else if let Some(fill) = find_prop(&def.p_pr, "shd")
        .and_then(|p| p.attributes.get("fill"))
        .filter(|v| v.as_str() != "auto")
    {
        b.shading_fill = fill.clone();
    }
    if let Some(sample) = b
        .top
        .as_ref()
        .or(b.bottom.as_ref())
        .or(b.left.as_ref())
        .or(b.right.as_ref())
        .or(b.between.as_ref())
        .or(b.bar.as_ref())
        .or(b.char_border.as_ref())
    {
        b.brush_style = sample.val.clone();
        b.brush_width_eighths = sample.size_eighths_pt;
        b.brush_color = sample.color.clone();
        b.brush_space_pt = sample.space_pt.to_string();
    }
    b
}

/// Syncs all `style_fmt.*` persistent `InputState` values when entering a sub-editor.
pub(in super::super) fn sync_style_fmt_inputs(
    ws: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let (fam, sz, col, before, after, fmt) = match target {
        StyleEditorHostKind::New => {
            let st = &ws.dialog_host.new_style;
            (
                st.font_family.clone(),
                st.font_size_pt.clone(),
                st.color_hex.clone(),
                st.space_before_pt.clone(),
                st.space_after_pt.clone(),
                st.format.clone(),
            )
        }
        StyleEditorHostKind::Modify => {
            let st = &ws.dialog_host.modify_style;
            (
                st.font_family.clone(),
                st.font_size_pt.clone(),
                st.color_hex.clone(),
                st.space_before_pt.clone(),
                st.space_after_pt.clone(),
                st.format.clone(),
            )
        }
    };
    match sub {
        StyleSubEditor::Font => {
            let (bold, italic) = mutate_host_target(ws, target, |t| (*t.bold, *t.italic));
            let f = &fmt.font;
            let mut st = super::super::formatting_dialogs::FontDialogState {
                family: fam,
                size_pt_text: sz,
                color_hex: col,
                bold,
                italic,
                ligatures: f.typography.features.ligatures,
                num_form: f.typography.features.num_form,
                num_spacing: f.typography.features.num_spacing,
                contextual_alternates: f.typography.features.contextual_alternates,
                stylistic_sets: f.typography.features.stylistic_sets,
                variation_values: f.typography.coordinates().unwrap_or_default(),
                underline: f.underline.clone(),
                strike: f.strike,
                double_strike: f.double_strike,
                all_caps: f.caps,
                small_caps: f.small_caps,
                subscript: f.subscript,
                superscript: f.superscript,
                letter_spacing_text: f.spacing_pt.clone(),
                position_text: f.position_pt.clone(),
                char_scale_pct_text: format!("{}%", f.scale_pct),
                kerning_min_pt_text: f.kern_pt.clone(),
                ..Default::default()
            };
            st.refresh_capabilities(&mut ws.state.session);
            super::super::prepare_formatting_dialog::sync_font_inputs(ws, st, window, cx);
            super::super::sync_input_pair(
                ws,
                "style_fmt.ul_color",
                &f.underline_color,
                "auto",
                window,
                cx,
            );
        }
        StyleSubEditor::Paragraph => {
            super::super::sync_input_pair(ws, "style_fmt.p_before", &before, "0 pt", window, cx);
            super::super::sync_input_pair(ws, "style_fmt.p_after", &after, "8 pt", window, cx);
            super::super::sync_input_pair(
                ws,
                "style_fmt.p_line",
                &fmt.para.line_value_text,
                "1.15",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.p_left",
                &fmt.para.left_indent_pt,
                "0 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.p_right",
                &fmt.para.right_indent_pt,
                "0 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.p_special",
                &fmt.para.special_by_pt,
                "0 pt",
                window,
                cx,
            );
        }
        StyleSubEditor::Tabs => {
            super::super::sync_input_pair(
                ws,
                "style_fmt.tab_pos",
                &fmt.tab_pos_text,
                "1.27 cm",
                window,
                cx,
            );
        }
        StyleSubEditor::Border => {
            super::super::sync_input_pair(
                ws,
                "style_fmt.bdr_color",
                &fmt.borders.brush_color,
                "000000",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.bdr_space",
                &fmt.borders.brush_space_pt,
                "4",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.shd_fill",
                &fmt.borders.shading_fill,
                "clear",
                window,
                cx,
            );
        }
        StyleSubEditor::Language => {
            super::super::sync_input_pair(
                ws,
                "style_fmt.lang_val",
                &fmt.language.lang,
                "en-US",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.lang_ea",
                &fmt.language.east_asia,
                "",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.lang_bidi",
                &fmt.language.bidi,
                "",
                window,
                cx,
            );
        }
        StyleSubEditor::Frame => {
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_w",
                &fmt.frame.w_pt,
                "144 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_h",
                &fmt.frame.h_pt,
                "0 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_x",
                &fmt.frame.x_pt,
                "0 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_y",
                &fmt.frame.y_pt,
                "0 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_hspace",
                &fmt.frame.h_space_pt,
                "9 pt",
                window,
                cx,
            );
            super::super::sync_input_pair(
                ws,
                "style_fmt.frame_vspace",
                &fmt.frame.v_space_pt,
                "0 pt",
                window,
                cx,
            );
        }
        StyleSubEditor::Numbering | StyleSubEditor::ShortcutKey => {}
    }
}

/// Applies edits from `style_fmt.*` inputs into the currently open style editor draft.
pub(in super::super) fn apply_style_fmt_input(
    h: &mut DialogHost,
    key: &str,
    val: String,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if h.new_style.active_sub_editor.is_some() {
        apply_style_fmt_input_to_target(
            StyleFmtInputTarget {
                font_family: &mut h.new_style.font_family,
                font_size_pt: &mut h.new_style.font_size_pt,
                color_hex: &mut h.new_style.color_hex,
                before_pt: &mut h.new_style.space_before_pt,
                after_pt: &mut h.new_style.space_after_pt,
                fmt: &mut h.new_style.format,
            },
            key,
            val,
        );
        h.new_style.validation_error = None;
        cx.notify();
    } else if h.modify_style.active_sub_editor.is_some() {
        apply_style_fmt_input_to_target(
            StyleFmtInputTarget {
                font_family: &mut h.modify_style.font_family,
                font_size_pt: &mut h.modify_style.font_size_pt,
                color_hex: &mut h.modify_style.color_hex,
                before_pt: &mut h.modify_style.space_before_pt,
                after_pt: &mut h.modify_style.space_after_pt,
                fmt: &mut h.modify_style.format,
            },
            key,
            val,
        );
        h.modify_style.validation_error = None;
        cx.notify();
    }
}

pub(super) fn apply_style_fmt_input_to_target(t: StyleFmtInputTarget<'_>, key: &str, val: String) {
    let StyleFmtInputTarget {
        font_family,
        font_size_pt,
        color_hex,
        before_pt,
        after_pt,
        fmt,
    } = t;
    match key {
        "style_fmt.font_family" => *font_family = val,
        "style_fmt.font_size" => *font_size_pt = val,
        "style_fmt.font_color" => *color_hex = val,
        "style_fmt.ul_color" => fmt.font.underline_color = val,
        "style_fmt.spacing" => fmt.font.spacing_pt = val,
        "style_fmt.scale" => fmt.font.scale_pct = val,
        "style_fmt.position" => fmt.font.position_pt = val,
        "style_fmt.kern" => fmt.font.kern_pt = val,
        "style_fmt.p_before" => *before_pt = val,
        "style_fmt.p_after" => *after_pt = val,
        "style_fmt.p_line" => fmt.para.line_value_text = val,
        "style_fmt.p_left" => fmt.para.left_indent_pt = val,
        "style_fmt.p_right" => fmt.para.right_indent_pt = val,
        "style_fmt.p_special" => fmt.para.special_by_pt = val,
        "style_fmt.tab_pos" => fmt.tab_pos_text = val,
        "style_fmt.bdr_color" => fmt.borders.brush_color = val,
        "style_fmt.bdr_space" => fmt.borders.brush_space_pt = val,
        "style_fmt.shd_fill" => {
            fmt.borders.shading_fill = val;
            fmt.borders.dirty = true;
        }
        "style_fmt.lang_val" => fmt.language.lang = val,
        "style_fmt.lang_ea" => fmt.language.east_asia = val,
        "style_fmt.lang_bidi" => fmt.language.bidi = val,
        "style_fmt.frame_w" => fmt.frame.w_pt = val,
        "style_fmt.frame_h" => fmt.frame.h_pt = val,
        "style_fmt.frame_x" => fmt.frame.x_pt = val,
        "style_fmt.frame_y" => fmt.frame.y_pt = val,
        "style_fmt.frame_hspace" => fmt.frame.h_space_pt = val,
        "style_fmt.frame_vspace" => fmt.frame.v_space_pt = val,
        _ => {}
    }
}

pub(super) fn mutate_host_target<R>(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    f: impl FnOnce(StyleTargetMut<'_>) -> R,
) -> R {
    match target {
        StyleEditorHostKind::New => {
            let s = &mut view.dialog_host.new_style;
            f(StyleTargetMut {
                kind: s.kind,
                font_family: &mut s.font_family,
                font_size_pt: &mut s.font_size_pt,
                bold: &mut s.bold,
                italic: &mut s.italic,
                color_hex: &mut s.color_hex,
                alignment: &mut s.alignment,
                space_before_pt: &mut s.space_before_pt,
                space_after_pt: &mut s.space_after_pt,
                redact: &mut s.redact,
                format: &mut s.format,
                active_sub_editor: &mut s.active_sub_editor,
                sub_editor_snapshot: &mut s.sub_editor_snapshot,
                validation_error: &mut s.validation_error,
            })
        }
        StyleEditorHostKind::Modify => {
            let s = &mut view.dialog_host.modify_style;
            f(StyleTargetMut {
                kind: s.kind,
                font_family: &mut s.font_family,
                font_size_pt: &mut s.font_size_pt,
                bold: &mut s.bold,
                italic: &mut s.italic,
                color_hex: &mut s.color_hex,
                alignment: &mut s.alignment,
                space_before_pt: &mut s.space_before_pt,
                space_after_pt: &mut s.space_after_pt,
                redact: &mut s.redact,
                format: &mut s.format,
                active_sub_editor: &mut s.active_sub_editor,
                sub_editor_snapshot: &mut s.sub_editor_snapshot,
                validation_error: &mut s.validation_error,
            })
        }
    }
}

pub(super) fn render_str_dropdown(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(String, String)],
    selected: &str,
    width_px: f32,
    on_select: impl Fn(&str, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = options.iter().map(|(_, lbl)| lbl.clone()).collect();
    let values: Vec<String> = options.iter().map(|(val, _)| val.clone()).collect();
    let sel_idx = options.iter().position(|(val, _)| val == selected);
    render_dropdown_index_selector(
        id,
        &labels,
        sel_idx,
        width_px,
        move |idx, window, app| {
            if let Some(val) = values.get(idx) {
                on_select(val.as_str(), window, app);
            }
        },
        cx,
    )
}

pub(in super::super) fn open_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    mutate_host_target(view, target, |t| {
        *t.sub_editor_snapshot = Some(StyleFormatSnapshot {
            font_family: t.font_family.clone(),
            font_size_pt: t.font_size_pt.clone(),
            bold: *t.bold,
            italic: *t.italic,
            color_hex: t.color_hex.clone(),
            alignment: t.alignment.clone(),
            space_before_pt: t.space_before_pt.clone(),
            space_after_pt: t.space_after_pt.clone(),
            redact: *t.redact,
            format: t.format.clone(),
        });
        t.format.shortcut.capturing = false;
        *t.active_sub_editor = Some(sub);
        *t.validation_error = None;
    });
    sync_style_fmt_inputs(view, target, sub, window, cx);
    cx.notify();
}

pub(in super::super) fn cancel_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) -> bool {
    let handled = mutate_host_target(view, target, |t| {
        let Some(sub) = *t.active_sub_editor else {
            return false;
        };
        if sub == StyleSubEditor::ShortcutKey && t.format.shortcut.capturing {
            t.format.shortcut.capturing = false;
            return true;
        }
        if let Some(prev) = t.sub_editor_snapshot.take() {
            *t.font_family = prev.font_family;
            *t.font_size_pt = prev.font_size_pt;
            *t.bold = prev.bold;
            *t.italic = prev.italic;
            *t.color_hex = prev.color_hex;
            *t.alignment = prev.alignment;
            *t.space_before_pt = prev.space_before_pt;
            *t.space_after_pt = prev.space_after_pt;
            *t.redact = prev.redact;
            *t.format = prev.format;
        }
        *t.active_sub_editor = None;
        *t.validation_error = None;
        true
    });
    if handled {
        sync_parent_style_inputs(view, target, window, cx);
        cx.notify();
    }
    handled
}

pub(in super::super) fn confirm_style_sub_editor(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) -> bool {
    let locale = view.state.session.locale();
    let cat = catalog(locale);
    let active = match target {
        StyleEditorHostKind::New => view.dialog_host.new_style.active_sub_editor,
        StyleEditorHostKind::Modify => view.dialog_host.modify_style.active_sub_editor,
    };
    let Some(sub) = active else {
        return false;
    };
    let font = (sub == StyleSubEditor::Font).then(|| view.dialog_host.font.clone());
    let res = mutate_host_target(view, target, |mut t| {
        if let Some(st) = font {
            let st = if st.clear_formatting {
                t.format.font = StyleFontExtDraft {
                    typography_dirty: true,
                    ..Default::default()
                };
                Default::default()
            } else {
                st
            };
            *t.font_family = st.family;
            *t.font_size_pt = st.size_pt_text;
            *t.color_hex = st.color_hex;
            *t.bold = st.bold;
            *t.italic = st.italic;
            let f = &mut t.format.font;
            let typography = rocx_store::StyleTypography {
                features: rocx_contracts::OpenTypeFeatureSettings {
                    ligatures: st.ligatures,
                    num_form: st.num_form,
                    num_spacing: st.num_spacing,
                    contextual_alternates: st.contextual_alternates,
                    stylistic_sets: st.stylistic_sets,
                },
                axes: st
                    .variation_values
                    .iter()
                    .map(|c| (c.tag, c.value.to_string()))
                    .collect(),
            };
            f.typography_dirty |= f.typography != typography;
            f.typography = typography;
            f.underline = st.underline;
            f.strike = st.strike;
            f.double_strike = st.double_strike;
            f.caps = st.all_caps;
            f.small_caps = st.small_caps;
            f.subscript = st.subscript;
            f.superscript = st.superscript;
            f.spacing_pt = st.letter_spacing_text;
            f.position_pt = st.position_text;
            f.scale_pct = st
                .char_scale_pct_text
                .trim()
                .trim_end_matches('%')
                .trim()
                .to_owned();
            f.kern_pt = st.kerning_min_pt_text;
        }
        let check = validate_sub_editor_draft(sub, &mut t, cat);
        match check {
            Ok(()) => {
                t.format.shortcut.capturing = false;
                *t.active_sub_editor = None;
                *t.sub_editor_snapshot = None;
                *t.validation_error = None;
                Ok(())
            }
            Err(msg) => {
                *t.validation_error = Some(msg);
                Err(())
            }
        }
    });
    if res.is_ok() {
        sync_parent_style_inputs(view, target, window, cx);
    }
    cx.notify();
    true
}

pub(super) fn validate_sub_editor_draft(
    sub: StyleSubEditor,
    t: &mut StyleTargetMut<'_>,
    cat: &Catalog,
) -> Result<(), String> {
    match sub {
        StyleSubEditor::Font | StyleSubEditor::Language => {
            let _ = t.format.build_r_pr(
                StyleRunPropInput {
                    kind: t.kind,
                    font_family: t.font_family,
                    font_size_pt: t.font_size_pt,
                    bold: *t.bold,
                    italic: *t.italic,
                    color_hex: t.color_hex,
                },
                cat,
            )?;
        }
        StyleSubEditor::Paragraph | StyleSubEditor::Frame => {
            let _ = t
                .format
                .build_p_pr(t.alignment, t.space_before_pt, t.space_after_pt, cat)?;
        }
        StyleSubEditor::Border => {
            let _ = t.format.borders.current_brush(cat)?;
            let _ = t.format.borders.to_p_border_writes()?;
            let _ = normalize_hex_or_auto(&t.format.borders.shading_fill, true, cat)?;
        }
        StyleSubEditor::Tabs => {}
        StyleSubEditor::Numbering => {
            if t.format.numbering.dirty
                && t.format.numbering.mode == StyleNumberingMode::Existing
                && t.format.numbering.existing_num_id.is_empty()
            {
                return Err(cat.translate("dialogs.validation.invalidNumber"));
            }
        }
        StyleSubEditor::ShortcutKey => {
            if let Some(pending) = t.format.shortcut.pending_chord
                && t.format.shortcut.shortcut != Some(pending)
                && t.format.shortcut.capturing
            {
                t.format.shortcut.shortcut = Some(pending);
                t.format.shortcut.dirty = true;
            }
        }
    }
    Ok(())
}

pub(super) fn sync_parent_style_inputs(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    match target {
        StyleEditorHostKind::New => {
            let sz = view.dialog_host.new_style.font_size_pt.clone();
            let bef = view.dialog_host.new_style.space_before_pt.clone();
            let aft = view.dialog_host.new_style.space_after_pt.clone();
            view.dialog_host
                .set_input_text("style.new_size", &sz, window, cx);
            view.dialog_host
                .set_input_text("style.new_before", &bef, window, cx);
            view.dialog_host
                .set_input_text("style.new_after", &aft, window, cx);
        }
        StyleEditorHostKind::Modify => view.dialog_host.sync_modify_style_inputs(window, cx),
    }
}
