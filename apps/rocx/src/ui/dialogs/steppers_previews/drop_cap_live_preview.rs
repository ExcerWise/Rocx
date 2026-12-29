use super::*;

pub(super) fn render_schematic_context_para(muted_ink: Hsla) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(2.5))
        .child(div().w(px(180.0)).h(px(2.5)).rounded_sm().bg(muted_ink))
        .child(div().w(px(152.0)).h(px(2.5)).rounded_sm().bg(muted_ink))
        .into_any_element()
}

pub(super) fn apply_alignment_to_row(row: Div, alignment: &str) -> Div {
    match alignment {
        "center" => row.justify_center(),
        "right" => row.justify_end(),
        _ => row.justify_start(),
    }
}

/// Renders the live Paragraph 3-paragraph schematic preview card.
pub fn render_paragraph_live_preview(
    st: &ParagraphDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_paragraph_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let muted_ink = tokens.page_border;
    let active_ink = tokens.caret;

    let mut active_lines = v_flex().w_full().gap(px(spec.line_gap_px));
    for (idx, pct) in spec.line_widths_pct.iter().enumerate() {
        let extra_left = if idx == 0 {
            spec.first_line_offset_px
        } else {
            spec.subsequent_line_offset_px
        };
        let mut row = h_flex().w_full().pl(px(extra_left)).child(
            div()
                .w(gpui_kit::relative(*pct))
                .h(px(3.5))
                .rounded_sm()
                .bg(active_ink),
        );
        row = apply_alignment_to_row(row, &spec.alignment);
        active_lines = active_lines.child(row);
    }

    let paper = v_flex()
        .w_full()
        .child(render_schematic_context_para(muted_ink))
        .child(
            div()
                .w_full()
                .mt(px(spec.space_before_px))
                .mb(px(spec.space_after_px))
                .pl(px(spec.left_indent_px))
                .pr(px(spec.right_indent_px))
                .child(active_lines),
        )
        .child(render_schematic_context_para(muted_ink))
        .into_any_element();

    let summary = format!(
        "{} · {}",
        spec.alignment,
        format_length(
            eval_pt_clamped(
                &st.left_indent_pt_text,
                st.indent_unit(),
                -1584.0,
                1584.0,
                0.0
            ),
            st.indent_unit(),
        )
    );
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}

pub(super) fn render_mini_page_sheet(
    spec: &PageSetupPreviewSpec,
    is_even_left_page: bool,
    tokens: &DocumentSurfaceTokens,
    cx: &App,
) -> AnyElement {
    let (base_l, base_r) = if spec.mirror_margins && is_even_left_page {
        (spec.margin_right_px, spec.margin_left_px)
    } else {
        (spec.margin_left_px, spec.margin_right_px)
    };
    let gutter_on_right = if spec.mirror_margins {
        is_even_left_page ^ spec.rtl_gutter
    } else {
        spec.rtl_gutter
    };
    let pad_l = base_l + if gutter_on_right { 0.0 } else { spec.gutter_px };
    let pad_r = base_r + if gutter_on_right { spec.gutter_px } else { 0.0 };

    let mut cols_row = h_flex()
        .flex_1()
        .w_full()
        .h_full()
        .gap(px(spec.column_gap_px));
    for col_idx in 0..spec.column_count {
        if col_idx > 0 && spec.column_separator {
            cols_row = cols_row.child(div().w(px(1.0)).h_full().bg(tokens.page_border));
        }
        let mut col = v_flex().flex_1().h_full().gap(px(2.0));
        col = match spec.vertical_align.as_str() {
            "center" => col.justify_center(),
            "bottom" => col.justify_end(),
            "both" => col.justify_between(),
            _ => col.justify_start(),
        };
        for line_i in 0..4 {
            let w_pct = if line_i == 3 { 0.65 } else { 1.0 };
            col = col.child(
                div()
                    .w(gpui_kit::relative(w_pct))
                    .h(px(2.0))
                    .rounded_sm()
                    .bg(tokens.caret.opacity(0.65)),
            );
        }
        cols_row = cols_row.child(col);
    }

    let mut sheet = div()
        .relative()
        .w(px(spec.sheet_width_px))
        .h(px(spec.sheet_height_px))
        .bg(tokens.paper_bg)
        .border_1()
        .border_color(tokens.active_page_border)
        .pt(px(spec.margin_top_px))
        .pb(px(spec.margin_bottom_px))
        .pl(px(pad_l))
        .pr(px(pad_r))
        .child(
            div()
                .w_full()
                .h_full()
                .border_1()
                .border_color(tokens.page_border.opacity(0.6))
                .p(px(2.0))
                .child(cols_row),
        );

    if spec.gutter_px >= 1.5 {
        let mut band = div()
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(spec.gutter_px))
            .bg(cx.theme().primary.opacity(0.16));
        band = if gutter_on_right {
            band.right_0()
        } else {
            band.left_0()
        };
        sheet = sheet.child(band);
    }
    sheet.into_any_element()
}

pub(crate) fn page_setup_preview_summary(
    st: &PageSetupDialogState,
    actual_column_count: usize,
    cat: &Catalog,
) -> String {
    let orientation_key = if st.orientation == "landscape" {
        "dialogs.pageSetup.landscape"
    } else {
        "dialogs.pageSetup.portrait"
    };
    let orientation = cat.translate(orientation_key);
    let count_str = actual_column_count.to_string();
    let cols = super::super::fmt_key(
        cat,
        "dialogs.pageSetup.columnsBadge",
        &[("count", &count_str)],
    );
    format!("{orientation} · {cols}")
}

/// Renders the live Page Setup sheet/spread preview card.
pub fn render_page_setup_live_preview(
    st: &PageSetupDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_page_setup_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);

    let mut sheets = h_flex()
        .w_full()
        .min_h(px(92.0))
        .items_center()
        .justify_center()
        .gap_3()
        .p_1()
        .rounded_sm()
        .bg(tokens.workspace_bg);
    if spec.mirror_margins {
        sheets = sheets
            .child(render_mini_page_sheet(&spec, true, &tokens, cx))
            .child(render_mini_page_sheet(&spec, false, &tokens, cx));
    } else {
        sheets = sheets.child(render_mini_page_sheet(&spec, false, &tokens, cx));
    }

    let summary = page_setup_preview_summary(st, spec.actual_column_count, cat);
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        sheets.into_any_element(),
        &tokens,
        cx,
    )
}

pub(super) fn render_horizontal_border_edge(spec: &BordersPreviewSpec, ink: Hsla) -> AnyElement {
    if spec.is_double {
        let seg = (spec.stroke_px / 3.0).max(1.0);
        return v_flex()
            .w_full()
            .gap(px(seg))
            .child(div().w_full().h(px(seg)).bg(ink))
            .child(div().w_full().h(px(seg)).bg(ink))
            .into_any_element();
    }
    if spec.is_dashed || spec.is_dotted {
        let count = if spec.is_dotted { 24 } else { 12 };
        let w = if spec.is_dotted {
            spec.stroke_px.max(1.5)
        } else {
            6.0
        };
        return h_flex()
            .w_full()
            .justify_between()
            .children((0..count).map(|_| div().w(px(w)).h(px(spec.stroke_px)).bg(ink)))
            .into_any_element();
    }
    div()
        .w_full()
        .h(px(spec.stroke_px))
        .bg(ink)
        .into_any_element()
}

pub(super) fn render_vertical_border_edge(spec: &BordersPreviewSpec, ink: Hsla) -> AnyElement {
    if spec.is_double {
        let seg = (spec.stroke_px / 3.0).max(1.0);
        return h_flex()
            .h_full()
            .gap(px(seg))
            .child(div().h_full().w(px(seg)).bg(ink))
            .child(div().h_full().w(px(seg)).bg(ink))
            .into_any_element();
    }
    if spec.is_dashed || spec.is_dotted {
        let count = if spec.is_dotted { 10 } else { 6 };
        let h = if spec.is_dotted {
            spec.stroke_px.max(1.5)
        } else {
            5.0
        };
        return v_flex()
            .h_full()
            .justify_between()
            .children((0..count).map(|_| div().w(px(spec.stroke_px)).h(px(h)).bg(ink)))
            .into_any_element();
    }
    div()
        .h_full()
        .w(px(spec.stroke_px))
        .bg(ink)
        .into_any_element()
}

/// Renders the live Borders & Shading preview card.
pub fn render_borders_live_preview_from_spec(
    spec: &BordersPreviewSpec,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let edge_ink: Hsla = spec
        .border_color_rgb
        .map_or(tokens.caret, |c| rgb(c).into());
    let fill_bg: Hsla = spec
        .shading_fill_rgb
        .map_or(tokens.paper_bg, |c| rgb(c).into());

    let inner_lines = v_flex()
        .flex_1()
        .gap(px(4.0))
        .p_2()
        .bg(fill_bg)
        .child(
            div()
                .w(gpui_kit::relative(0.92))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        )
        .child(
            div()
                .w(gpui_kit::relative(0.84))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        )
        .child(
            div()
                .w(gpui_kit::relative(0.58))
                .h(px(3.0))
                .rounded_sm()
                .bg(tokens.caret),
        );

    let middle = h_flex()
        .w_full()
        .items_stretch()
        .when(spec.left, |r| {
            r.child(render_vertical_border_edge(spec, edge_ink))
        })
        .child(inner_lines)
        .when(spec.right, |r| {
            r.child(render_vertical_border_edge(spec, edge_ink))
        });

    let framed = v_flex()
        .w_full()
        .when(spec.top, |b| {
            b.child(render_horizontal_border_edge(spec, edge_ink))
        })
        .child(middle)
        .when(spec.bottom, |b| {
            b.child(render_horizontal_border_edge(spec, edge_ink))
        })
        .into_any_element();

    let pt = f64::from(spec.width_eighths_pt) / 8.0;
    let summary = format!("{} · {} pt", spec.border_style, format_num_trim(pt));
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        framed,
        &tokens,
        cx,
    )
}

pub fn render_borders_live_preview(
    st: &BordersShadingDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_borders_preview_spec(st);
    render_borders_live_preview_from_spec(&spec, cat, cx)
}

pub fn render_page_borders_live_preview(
    st: &PageBordersDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_page_borders_preview_spec(st);
    render_borders_live_preview_from_spec(&spec, cat, cx)
}

pub(crate) fn style_preview_sample_text(cat: &Catalog) -> String {
    cat.translate("stylesDialog.previewSample")
}

/// Renders the shared live Style preview card used by `NewStyle` and `ModifyStyle`.
pub fn render_style_live_preview(
    input: &StylePreviewInput<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_style_preview_spec(input);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let ink: Hsla = spec.color_rgb.map_or(tokens.caret, |c| rgb(c).into());
    let weight = if spec.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };

    let raw_sample = style_preview_sample_text(cat);
    let sample_text = if spec.caps {
        raw_sample.to_uppercase()
    } else {
        raw_sample
    };
    let mut sample = div()
        .font_family(SharedString::from(spec.font_family.clone()))
        .text_size(px(spec.preview_px))
        .font_weight(weight)
        .text_color(ink)
        .child(sample_text);
    if spec.italic {
        sample = sample.italic();
    }
    if spec.underline {
        sample = sample.underline();
    }
    if spec.strike {
        sample = sample.line_through();
    }

    let mut sample_row = apply_alignment_to_row(h_flex().w_full(), &spec.alignment).child(sample);
    if let Some(bg) = spec.shading_rgb {
        sample_row = sample_row.bg(rgb(bg)).px_2().py_1().rounded(px(3.0));
    }
    if spec.has_border {
        sample_row = sample_row
            .border_1()
            .border_color(ink)
            .px_2()
            .py_1()
            .rounded(px(3.0));
    }
    if spec.redacted {
        let (fill, border) = if cx.theme().is_dark() {
            (gpui_kit::rgba(0xf871_7144), gpui_kit::rgba(0xf871_71eb))
        } else {
            (gpui_kit::rgba(0xdc26_2638), gpui_kit::rgba(0xb91c_1cdc))
        };
        sample_row = sample_row
            .bg(fill)
            .border_1()
            .border_color(border)
            .px_2()
            .py_1()
            .rounded(px(3.0));
    }
    let paper = v_flex()
        .w_full()
        .child(render_schematic_context_para(tokens.page_border))
        .child(
            div()
                .w_full()
                .mt(px(spec.space_before_px))
                .mb(px(spec.space_after_px))
                .child(sample_row),
        )
        .child(render_schematic_context_para(tokens.page_border))
        .into_any_element();

    let summary = spec.summary_override.unwrap_or_else(|| {
        format!(
            "{} · {} pt",
            spec.font_family,
            format_num_trim(spec.size_pt)
        )
    });
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}

/// Computes the pure [`DropCapPreviewSpec`] from live [`DropCapDialogState`].
#[must_use]
pub fn build_drop_cap_preview_spec(st: &DropCapDialogState) -> DropCapPreviewSpec {
    let lines = eval_scalar(&st.lines_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(3usize, |v| (v.round() as usize).clamp(1, 10));
    let char_count = eval_scalar(&st.char_count_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1usize, |v| (v.round() as usize).clamp(1, 10));
    let distance_pt = eval_pt_clamped(&st.distance_pt_text, LengthUnit::Pt, 0.0, 72.0, 0.0);
    let gap_px = ((distance_pt as f32) * 0.35).clamp(2.0, 14.0);
    let font_family = if st.font_family.trim().is_empty() {
        "Calibri".to_owned()
    } else {
        st.font_family.trim().to_owned()
    };
    let sample = "DropCapTxt";
    let cap_sample: String = sample.chars().take(char_count).collect();
    DropCapPreviewSpec {
        mode: st.mode,
        lines,
        distance_pt,
        gap_px,
        font_family,
        cap_sample,
    }
}

pub(super) fn render_drop_cap_line_bar(
    width_pct: f32,
    tokens: &DocumentSurfaceTokens,
) -> AnyElement {
    div()
        .w(gpui_kit::relative(width_pct))
        .h(px(3.5))
        .rounded_sm()
        .bg(tokens.caret)
        .into_any_element()
}

/// Renders the schematic live preview card for `ActiveDialog::DropCap`.
pub fn render_drop_cap_live_preview(
    st: &DropCapDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_drop_cap_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let visible_dropped_lines = spec.lines.min(5);
    let cap_h = (visible_dropped_lines as f32) * 8.5;
    let cap_box = div()
        .px(px(5.0))
        .h(px(cap_h))
        .rounded_sm()
        .border_1()
        .border_color(tokens.page_border)
        .bg(tokens.paper_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .font_family(SharedString::from(spec.font_family.clone()))
                .text_size(px((cap_h * 0.72).clamp(14.0, 32.0)))
                .font_weight(FontWeight::BOLD)
                .text_color(tokens.caret)
                .child(spec.cap_sample.clone()),
        );

    let paper = match spec.mode {
        DropCapMode::None => v_flex()
            .w_full()
            .gap(px(5.0))
            .child(render_drop_cap_line_bar(0.95, &tokens))
            .child(render_drop_cap_line_bar(0.90, &tokens))
            .child(render_drop_cap_line_bar(0.88, &tokens))
            .child(render_drop_cap_line_bar(0.65, &tokens))
            .into_any_element(),
        DropCapMode::Dropped => {
            let mut side_lines = v_flex().flex_1().gap(px(5.0));
            for i in 0..visible_dropped_lines {
                let w = if i + 1 == visible_dropped_lines {
                    0.88
                } else {
                    0.96
                };
                side_lines = side_lines.child(render_drop_cap_line_bar(w, &tokens));
            }
            v_flex()
                .w_full()
                .gap(px(5.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap(px(spec.gap_px))
                        .child(cap_box)
                        .child(side_lines),
                )
                .child(render_drop_cap_line_bar(0.95, &tokens))
                .child(render_drop_cap_line_bar(0.72, &tokens))
                .into_any_element()
        }
        DropCapMode::InMargin => {
            let mut body_lines = v_flex().flex_1().gap(px(5.0));
            for _ in 0..visible_dropped_lines {
                body_lines = body_lines.child(render_drop_cap_line_bar(0.95, &tokens));
            }
            body_lines = body_lines
                .child(render_drop_cap_line_bar(0.92, &tokens))
                .child(render_drop_cap_line_bar(0.64, &tokens));
            h_flex()
                .w_full()
                .items_start()
                .gap(px(spec.gap_px))
                .child(cap_box)
                .child(
                    div()
                        .flex_1()
                        .pl(px(4.0))
                        .border_l_1()
                        .border_color(tokens.page_border)
                        .child(body_lines),
                )
                .into_any_element()
        }
    };

    let mode_label = match spec.mode {
        DropCapMode::None => cat.translate("dropCap.none"),
        DropCapMode::Dropped => cat.translate("dropCap.dropped"),
        DropCapMode::InMargin => cat.translate("dropCap.inMargin"),
    };
    let summary = format!(
        "{} · {} · {} pt",
        mode_label,
        spec.lines,
        format_num_trim(spec.distance_pt)
    );
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}

/// Computes the pure [`LineNumbersPreviewSpec`] from live [`LineNumbersDialogState`].
#[must_use]
pub fn build_line_numbers_preview_spec(st: &LineNumbersDialogState) -> LineNumbersPreviewSpec {
    let start_at = eval_scalar(&st.start_at_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1u32, |v| (v.round() as i64).clamp(1, 32_767) as u32);
    let count_by = eval_scalar(&st.count_by_text)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(1u16, |v| (v.round() as i64).clamp(1, 100) as u16);
    let distance_pt = eval_pt_clamped(&st.from_text_pt_text, LengthUnit::Pt, 0.0, 720.0, 18.0);
    let gap_px = ((distance_pt as f32) * 0.4).clamp(4.0, 22.0);
    let mut lines = Vec::with_capacity(5);
    if st.enabled {
        let mut next_num = start_at;
        for idx in 0..5usize {
            if st.suppress_paragraph && idx < 2 {
                lines.push(None);
                continue;
            }
            let num = next_num;
            next_num = next_num.saturating_add(1);
            if count_by <= 1 || num.is_multiple_of(u32::from(count_by)) {
                lines.push(Some(num));
            } else {
                lines.push(None);
            }
        }
    } else {
        lines.resize(5, None);
    }
    LineNumbersPreviewSpec {
        enabled: st.enabled,
        restart: st.restart,
        start_at,
        count_by,
        distance_pt,
        gap_px,
        suppress_paragraph: st.suppress_paragraph,
        lines,
    }
}

/// Renders the schematic live preview card for `ActiveDialog::LineNumbers`.
pub fn render_line_numbers_live_preview(
    st: &LineNumbersDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_line_numbers_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let widths = [0.92f32, 0.72, 0.95, 0.88, 0.64];
    let mut rows = v_flex().w_full().gap(px(4.5));
    for (idx, width_pct) in widths.iter().enumerate() {
        let num_label = spec
            .lines
            .get(idx)
            .copied()
            .flatten()
            .map(|n| n.to_string())
            .unwrap_or_default();
        rows = rows.child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spec.gap_px))
                .child(
                    div()
                        .w(px(28.0))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .flex()
                        .justify_end()
                        .child(num_label),
                )
                .child(
                    div()
                        .flex_1()
                        .child(render_drop_cap_line_bar(*width_pct, &tokens)),
                ),
        );
    }
    let summary = if spec.enabled {
        let mode_key = match spec.restart {
            LineNumberRestart::NewPage => "dialogs.lineNumbers.restartEachPage",
            LineNumberRestart::NewSection => "dialogs.lineNumbers.restartEachSection",
            LineNumberRestart::Continuous => "dialogs.lineNumbers.continuous",
        };
        format!(
            "{} · {} · {} pt",
            cat.translate(mode_key),
            spec.start_at,
            format_num_trim(spec.distance_pt)
        )
    } else {
        cat.translate("dialogs.lineNumbers.none")
    };
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        rows.into_any_element(),
        &tokens,
        cx,
    )
}

pub(super) fn expand_preview_lvl_text(
    pattern: &str,
    starts: &[u32; 9],
    formats: &[NumberFormat; 9],
    is_lgl: bool,
) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(&next) = chars.peek()
            && ('1'..='9').contains(&next)
        {
            chars.next();
            let idx = (next as usize) - ('1' as usize);
            let fmt =
                if is_lgl && !matches!(formats[idx], NumberFormat::Bullet | NumberFormat::None) {
                    NumberFormat::Decimal
                } else {
                    formats[idx]
                };
            out.push_str(&fmt.format_value(starts[idx]));
            continue;
        }
        out.push(ch);
    }
    out
}

/// Computes the pure [`MultilevelListPreviewSpec`] from live [`MultilevelListDialogState`].
#[must_use]
pub fn build_multilevel_list_preview_spec(
    st: &MultilevelListDialogState,
) -> MultilevelListPreviewSpec {
    let mut snapshot = st.clone();
    snapshot.flush_active_level_inputs();
    let mut starts = [1u32; 9];
    let mut formats = [NumberFormat::Decimal; 9];
    for (idx, lvl) in snapshot.levels.iter().enumerate() {
        starts[idx] = lvl.start;
        formats[idx] = NumberFormat::from_wml(&lvl.num_fmt);
    }
    let rows = snapshot
        .levels
        .iter()
        .take(5)
        .map(|lvl| {
            let marker = if formats[usize::from(lvl.ilvl)] == NumberFormat::Bullet
                && !lvl.lvl_text.contains('%')
            {
                lvl.lvl_text.clone()
            } else {
                expand_preview_lvl_text(&lvl.lvl_text, &starts, &formats, lvl.is_lgl)
            };
            let indent_px =
                ((f64::from(lvl.indent_left_twips) / 20.0).clamp(0.0, 96.0) * 0.5) as f32;
            MultilevelListPreviewRow {
                ilvl: lvl.ilvl,
                marker,
                indent_px,
                linked_style_id: lvl.linked_style_id.clone(),
            }
        })
        .collect();
    MultilevelListPreviewSpec {
        active_level: snapshot.active_level.min(8),
        rows,
    }
}

/// Renders the schematic live preview card for `ActiveDialog::MultilevelList`.
pub fn render_multilevel_list_live_preview(
    st: &MultilevelListDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let spec = build_multilevel_list_preview_spec(st);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let mut rows = v_flex().w_full().gap(px(4.0));
    for row in &spec.rows {
        let is_active = row.ilvl == spec.active_level;
        let sample_lbl = row
            .linked_style_id
            .as_ref()
            .map_or_else(|| format!("Level {}", row.ilvl + 1), Clone::clone);
        let marker_color = if is_active {
            cx.theme().primary
        } else {
            cx.theme().foreground
        };
        rows = rows.child(
            h_flex()
                .w_full()
                .pl(px(row.indent_px))
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(marker_color)
                        .child(format!("{} {}", row.marker, sample_lbl)),
                )
                .child(
                    div()
                        .flex_1()
                        .child(render_drop_cap_line_bar(0.65, &tokens)),
                ),
        );
    }
    let summary = format!(
        "{} {}",
        cat.translate("dialogs.multilevelList.level"),
        spec.active_level + 1
    );
    preview_card_shell(
        cat.translate("dialogs.multilevelList.preview"),
        summary,
        rows.into_any_element(),
        &tokens,
        cx,
    )
}

pub(super) fn clean_preview_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}
