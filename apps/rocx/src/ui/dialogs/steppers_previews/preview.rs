use super::*;

/// Maps GPUI keyboard modifiers into [`StepModifier`] (`Shift` = Coarse 10x, `Ctrl/Cmd` = Fine 0.1x).
#[must_use]
pub const fn step_modifier_from_gpui(mods: Modifiers) -> StepModifier {
    if mods.shift {
        StepModifier::Coarse
    } else if mods.control || mods.platform {
        StepModifier::Fine
    } else {
        StepModifier::Normal
    }
}

/// Extracts signed wheel step direction (`+1` scroll up / increment, `-1` scroll down / decrement, `0` none).
#[must_use]
pub fn scroll_direction_from_delta(delta: ScrollDelta) -> i32 {
    let dy = match delta {
        ScrollDelta::Lines(pt) => pt.y,
        ScrollDelta::Pixels(pt) => f32::from(pt.y),
    };
    if !dy.is_finite() || dy.abs() <= f32::EPSILON {
        0
    } else if dy > 0.0 {
        1
    } else {
        -1
    }
}

/// Computes unit-aware [`StepperValueKind`] for mouse-scroll stepping (`0.1 cm`, `1 mm`, `0.1 in`, `1 px`, `1 pt`)
/// scaled by `modifier`.
#[must_use]
pub fn mouse_scroll_step_kind(
    raw: &str,
    kind: StepperValueKind,
    system: MeasurementSystem,
    modifier: StepModifier,
) -> StepperValueKind {
    match kind {
        StepperValueKind::LengthPt { min_pt, max_pt, .. } => {
            let unit = LengthUnit::infer_from_text(raw, system.default_length_unit());
            StepperValueKind::LengthInUnit {
                unit,
                step_pt: unit.step_points(modifier),
                min_pt,
                max_pt,
            }
        }
        StepperValueKind::LengthInUnit {
            unit,
            min_pt,
            max_pt,
            ..
        } => {
            let active_unit = LengthUnit::infer_from_text(raw, unit);
            StepperValueKind::LengthInUnit {
                unit: active_unit,
                step_pt: active_unit.step_points(modifier),
                min_pt,
                max_pt,
            }
        }
        StepperValueKind::FontSizePt => StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: LengthUnit::Pt.step_points(modifier),
            min_pt: 1.0,
            max_pt: 1638.0,
        },
        StepperValueKind::Percent { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step * 10.0,
                StepModifier::Fine => (step * 0.1).max(0.1),
            };
            StepperValueKind::Percent {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::Integer { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step.saturating_mul(10),
                StepModifier::Fine => 1,
            };
            StepperValueKind::Integer {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::Scalar { step, min, max } => {
            let scaled = match modifier {
                StepModifier::Normal => step,
                StepModifier::Coarse => step * 10.0,
                StepModifier::Fine => (step * 0.1).max(0.01),
            };
            StepperValueKind::Scalar {
                step: scaled,
                min,
                max,
            }
        }
        StepperValueKind::AngleDeg => StepperValueKind::Scalar {
            step: match modifier {
                StepModifier::Normal => 1.0,
                StepModifier::Coarse => 10.0,
                StepModifier::Fine => 0.1,
            },
            min: -360.0,
            max: 360.0,
        },
    }
}

/// Renders a `[−] Input [+]` numeric stepper row wired to `DialogHost` and live dialog state,
/// supporting mouse-scroll increments with `Shift` (10x coarse) and `Ctrl` (0.1x fine) modifiers.
pub(crate) fn render_numeric_stepper(
    host: &DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cfg: NumericStepperConfig<'_>,
    cx: &App,
) -> AnyElement {
    let Some(entity) = host.inputs.get(cfg.key) else {
        return div().w(px(cfg.width_px)).h(px(32.0)).into_any_element();
    };
    let input_w = (cfg.width_px.max(132.0) - 56.0).max(68.0);
    let key = cfg.key;
    let kind = cfg.kind;
    let system = cfg.system;
    let w_dec = weak.clone();
    let w_inc = weak.clone();
    let w_scroll = weak;
    let dec_id = SharedString::from(format!("step-dec-{key}"));
    let inc_id = SharedString::from(format!("step-inc-{key}"));
    let scroll_id = SharedString::from(format!("step-scroll-{key}"));
    let (dec_tip, inc_tip) = stepper_button_tooltips(cfg.cat);

    h_flex()
        .id(scroll_id)
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            step_numeric_field_on_scroll(&w_scroll, key, kind, system, ev, window, app);
        })
        .child(
            Button::new(dec_id)
                .small()
                .h(gpui_kit::rems(2.0))
                .flex_shrink_0()
                .outline()
                .icon(lucide_15_icon(IconName::Minus))
                .tooltip(dec_tip)
                .on_click(move |_, window, app| {
                    dispatch_stepper_click(&w_dec, key, kind, -1, system, window, app);
                }),
        )
        .child(
            super::super::configure_dialog_single_line_input(
                Input::new(entity).small().w(px(input_w)),
                true,
            )
            .flex_shrink_0(),
        )
        .child(
            Button::new(inc_id)
                .small()
                .h(gpui_kit::rems(2.0))
                .flex_shrink_0()
                .outline()
                .icon(lucide_15_icon(IconName::Plus))
                .tooltip(inc_tip)
                .on_click(move |_, window, app| {
                    dispatch_stepper_click(&w_inc, key, kind, 1, system, window, app);
                }),
        )
        .into_any_element()
}

// --- Pure Live Preview Models & Helpers ---

pub(super) fn step_numeric_field_on_scroll(
    weak: &WeakEntity<AppWorkspaceView>,
    key: &'static str,
    kind: StepperValueKind,
    system: MeasurementSystem,
    ev: &ScrollEvent,
    window: &mut gpui_kit::Window,
    app: &mut App,
) {
    let dir = scroll_direction_from_delta(ev.delta);
    if dir == 0 {
        return;
    }
    app.stop_propagation();
    window.prevent_default();
    let modifier = step_modifier_from_gpui(ev.modifiers);
    let raw = weak
        .upgrade()
        .map(|ent| {
            let view = ent.read(app);
            view.dialog_host
                .inputs
                .get(key)
                .map(|i| i.read(app).value().to_string())
                .filter(|s| key != "watermark.pic_scale" || !s.trim().eq_ignore_ascii_case("auto"))
                .or_else(|| read_host_numeric_text(&view.dialog_host, key))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let scroll_kind = mouse_scroll_step_kind(&raw, kind, system, modifier);
    dispatch_stepper_click(weak, key, scroll_kind, dir, system, window, app);
}

/// Renders a standalone numeric `Input` wrapped with mouse-scroll increment/decrement support
/// honoring unit-specific steps and `Shift` (10x) / `Ctrl` (0.1x) modifiers.
pub(crate) fn wrap_numeric_input_with_scroll(
    weak: WeakEntity<AppWorkspaceView>,
    host: &DialogHost,
    key: &'static str,
    width_px: Option<f32>,
    kind: StepperValueKind,
    system: MeasurementSystem,
) -> AnyElement {
    let input_el = match width_px {
        Some(w) => super::super::input_control(host, key, w),
        None => super::super::input_control_full_width(host, key),
    };
    let scroll_id = SharedString::from(format!("num-scroll-{key}"));
    div()
        .id(scroll_id)
        .when(width_px.is_none(), |d| d.w_full().min_w_0())
        .on_scroll(move |ev: &ScrollEvent, window, app| {
            step_numeric_field_on_scroll(&weak, key, kind, system, ev, window, app);
        })
        .child(input_el)
        .into_any_element()
}

pub(super) fn parse_rgb_u24(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("clear")
    {
        return None;
    }
    let (r, g, b) = super::super::color_picker::parse_hex_rgb(trimmed)?;
    Some((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
}

pub(super) fn eval_pt_clamped(
    raw: &str,
    unit: LengthUnit,
    min: f64,
    max: f64,
    fallback: f64,
) -> f64 {
    eval_length_pt(raw, unit)
        .ok()
        .filter(|v| v.is_finite())
        .map_or(fallback, |v| v.clamp(min, max))
}

/// Computes the pure [`FontPreviewSpec`] from live [`FontDialogState`].
#[must_use]
pub fn build_font_preview_spec(st: &FontDialogState, _cat: &Catalog) -> FontPreviewSpec {
    let family = {
        let t = st.family.trim();
        if t.is_empty() {
            "Calibri".to_owned()
        } else {
            t.to_owned()
        }
    };
    if st.clear_formatting {
        return FontPreviewSpec {
            family,
            size_pt: 11.0,
            preview_px: 12.0,
            underline_style: "none".to_owned(),
            sample_text: "AaBbCcYyZz 123".to_owned(),
            clear_formatting: true,
            ..FontPreviewSpec::default()
        };
    }
    let size_pt = eval_pt_clamped(&st.size_pt_text, LengthUnit::Pt, 1.0, 1638.0, 11.0);
    let preview_px = (size_pt as f32).clamp(9.0, 34.0);
    let letter_spacing_pt = eval_pt_clamped(
        &st.letter_spacing_text,
        LengthUnit::Pt,
        -1584.0,
        1584.0,
        0.0,
    );
    let pos_pt = eval_pt_clamped(&st.position_text, LengthUnit::Pt, -1584.0, 1584.0, 0.0);
    let subscript = st.subscript;
    let superscript = !subscript && st.superscript;
    let script_shift = if subscript {
        4.0
    } else if superscript {
        -4.0
    } else {
        0.0
    };
    let baseline_shift_px = script_shift - ((pos_pt as f32) * 0.4).clamp(-10.0, 10.0);
    let all_caps = st.all_caps;
    let small_caps = !all_caps && st.small_caps;
    let base_sample = "AaBbCcYyZz 123";
    let sample_text = if all_caps || small_caps {
        base_sample.to_uppercase()
    } else {
        base_sample.to_owned()
    };

    FontPreviewSpec {
        family,
        size_pt,
        preview_px,
        bold: st.bold,
        italic: st.italic,
        underline_style: st.underline.clone(),
        has_underline: st.underline != "none",
        strike: st.strike,
        double_strike: st.double_strike,
        all_caps,
        small_caps,
        subscript,
        superscript,
        baseline_shift_px,
        letter_spacing_pt,
        color_rgb: parse_rgb_u24(&st.color_hex),
        highlight_rgb: None,
        sample_text,
        clear_formatting: false,
    }
}

/// Computes the pure [`ParagraphPreviewSpec`] from live [`ParagraphDialogState`].
#[must_use]
pub fn build_paragraph_preview_spec(st: &ParagraphDialogState) -> ParagraphPreviewSpec {
    let unit = st.indent_unit();
    let left_pt = eval_pt_clamped(&st.left_indent_pt_text, unit, -1584.0, 1584.0, 0.0);
    let right_pt = eval_pt_clamped(&st.right_indent_pt_text, unit, -1584.0, 1584.0, 0.0);
    let special_pt = eval_pt_clamped(&st.special_by_pt_text, unit, 0.0, 1584.0, 36.0);
    let before_pt = eval_pt_clamped(&st.space_before_pt_text, LengthUnit::Pt, 0.0, 1584.0, 0.0);
    let after_pt = eval_pt_clamped(&st.space_after_pt_text, LengthUnit::Pt, 0.0, 1584.0, 8.0);

    let (first_line_offset_px, subsequent_line_offset_px) = match st.special_indent {
        SpecialIndentKind::None => (0.0, 0.0),
        SpecialIndentKind::FirstLine => (((special_pt as f32) * 0.25).clamp(0.0, 32.0), 0.0),
        SpecialIndentKind::Hanging => (0.0, ((special_pt as f32) * 0.25).clamp(0.0, 32.0)),
    };

    let line_gap_px = if st.line_rule == "auto" {
        let mult = eval_scalar(&st.line_value_text)
            .ok()
            .filter(|v| v.is_finite())
            .map_or(1.15, |v| v.clamp(0.5, 4.0));
        (((mult as f32) - 1.0) * 6.0 + 3.0).clamp(1.0, 18.0)
    } else {
        let pt = eval_pt_clamped(&st.line_value_text, LengthUnit::Pt, 1.0, 1584.0, 14.0);
        (((pt as f32) / 12.0 - 1.0) * 6.0 + 3.0).clamp(1.0, 18.0)
    };

    let line_widths_pct = match st.alignment.as_str() {
        "both" | "distribute" => [1.0, 1.0, 0.64],
        "center" => [0.84, 0.92, 0.56],
        "right" => [0.86, 0.78, 0.54],
        _ => [0.90, 0.82, 0.54],
    };

    ParagraphPreviewSpec {
        alignment: st.alignment.clone(),
        left_indent_px: ((left_pt as f32) * 0.22).clamp(0.0, 56.0),
        right_indent_px: ((right_pt as f32) * 0.22).clamp(0.0, 56.0),
        first_line_offset_px,
        subsequent_line_offset_px,
        space_before_px: ((before_pt as f32) * 0.35).clamp(2.0, 22.0),
        space_after_px: ((after_pt as f32) * 0.35).clamp(2.0, 22.0),
        line_gap_px,
        line_widths_pct,
    }
}

/// Computes the pure [`PageSetupPreviewSpec`] from live [`PageSetupDialogState`].
#[must_use]
pub fn build_page_setup_preview_spec(st: &PageSetupDialogState) -> PageSetupPreviewSpec {
    let unit = st.unit();
    let mut w_pt = eval_pt_clamped(&st.width_in_text, unit, 72.0, 1584.0, 612.0);
    let mut h_pt = eval_pt_clamped(&st.height_in_text, unit, 72.0, 1584.0, 792.0);
    let is_landscape = st.orientation == "landscape";
    if (is_landscape && w_pt < h_pt) || (!is_landscape && w_pt > h_pt) {
        std::mem::swap(&mut w_pt, &mut h_pt);
    }

    let max_box_h = 84.0_f64;
    let max_box_w = if st.mirror_margins {
        96.0_f64
    } else {
        116.0_f64
    };
    let scale = (max_box_w / w_pt).min(max_box_h / h_pt);

    let m_top = eval_pt_clamped(&st.margin_top_in_text, unit, 0.0, 720.0, 72.0);
    let m_bot = eval_pt_clamped(&st.margin_bottom_in_text, unit, 0.0, 720.0, 72.0);
    let m_left = eval_pt_clamped(&st.margin_left_in_text, unit, 0.0, 720.0, 72.0);
    let m_right = eval_pt_clamped(&st.margin_right_in_text, unit, 0.0, 720.0, 72.0);
    let gutter = eval_pt_clamped(&st.gutter_text, unit, 0.0, 720.0, 0.0);
    let col_space = eval_pt_clamped(&st.columns_space_text, unit, 0.0, 720.0, 36.0);
    let actual_cols = eval_scalar(&st.columns_count_text)
        .ok()
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map_or(1usize, |v| (v.round() as usize).clamp(1, 45));

    let sheet_w = (w_pt * scale).max(32.0) as f32;
    let sheet_h = (h_pt * scale).max(32.0) as f32;

    PageSetupPreviewSpec {
        is_landscape,
        mirror_margins: st.mirror_margins,
        sheet_count: if st.mirror_margins { 2 } else { 1 },
        sheet_width_px: sheet_w,
        sheet_height_px: sheet_h,
        margin_top_px: ((m_top * scale) as f32).clamp(2.0, sheet_h * 0.32),
        margin_bottom_px: ((m_bot * scale) as f32).clamp(2.0, sheet_h * 0.32),
        margin_left_px: ((m_left * scale) as f32).clamp(2.0, sheet_w * 0.32),
        margin_right_px: ((m_right * scale) as f32).clamp(2.0, sheet_w * 0.32),
        gutter_px: ((gutter * scale) as f32).clamp(0.0, sheet_w * 0.22),
        rtl_gutter: st.rtl_gutter,
        vertical_align: st.vertical_align.clone(),
        column_count: actual_cols.min(6),
        actual_column_count: actual_cols,
        column_gap_px: ((col_space * scale) as f32).clamp(2.0, 8.0),
        column_separator: st.columns_separator,
    }
}

pub(super) fn build_borders_spec_common(
    edges: [bool; 4],
    border_style: &str,
    width_eighths_pt: u32,
    color_hex: &str,
    shading_fill_hex: Option<&str>,
) -> BordersPreviewSpec {
    let [top, bottom, left, right] = edges;
    let base_pt = ((width_eighths_pt.min(255) as f32) / 8.0).clamp(0.5, 8.0);
    let is_double = border_style == "double";
    let stroke_px = if border_style == "thick" {
        (base_pt * 1.35).clamp(1.5, 9.0)
    } else if is_double {
        base_pt.max(2.0)
    } else {
        base_pt.max(1.0)
    };
    BordersPreviewSpec {
        top,
        bottom,
        left,
        right,
        border_style: border_style.to_owned(),
        width_eighths_pt,
        stroke_px,
        is_double,
        is_dashed: border_style == "dashed",
        is_dotted: border_style == "dotted",
        border_color_rgb: parse_rgb_u24(color_hex),
        shading_fill_rgb: shading_fill_hex.and_then(parse_rgb_u24),
    }
}

/// Computes the pure [`BordersPreviewSpec`] from live [`BordersShadingDialogState`].
#[must_use]
pub fn build_borders_preview_spec(st: &BordersShadingDialogState) -> BordersPreviewSpec {
    build_borders_spec_common(
        [st.top, st.bottom, st.left, st.right],
        &st.border_style,
        st.width_eighths_pt,
        &st.color_hex,
        Some(&st.shading_fill_hex),
    )
}

/// Computes the pure [`BordersPreviewSpec`] from live [`PageBordersDialogState`].
#[must_use]
pub fn build_page_borders_preview_spec(st: &PageBordersDialogState) -> BordersPreviewSpec {
    build_borders_spec_common(
        [st.top, st.bottom, st.left, st.right],
        &st.border_style,
        st.width_eighths_pt,
        &st.color_hex,
        None,
    )
}

/// Computes the pure [`StylePreviewSpec`] from shared [`StylePreviewInput`].
#[must_use]
pub fn build_style_preview_spec(input: &StylePreviewInput<'_>) -> StylePreviewSpec {
    let font_family = {
        let t = input.font_family.trim();
        if t.is_empty() {
            "Calibri".to_owned()
        } else {
            t.to_owned()
        }
    };
    let size_pt = eval_pt_clamped(input.font_size_pt, LengthUnit::Pt, 1.0, 1638.0, 11.0);
    let before_pt = eval_pt_clamped(input.space_before_pt, LengthUnit::Pt, 0.0, 1584.0, 0.0);
    let after_pt = eval_pt_clamped(input.space_after_pt, LengthUnit::Pt, 0.0, 1584.0, 8.0);
    StylePreviewSpec {
        font_family,
        size_pt,
        preview_px: (size_pt as f32).clamp(9.0, 26.0),
        bold: input.bold,
        italic: input.italic,
        underline: input.underline,
        strike: input.strike,
        caps: input.caps,
        color_rgb: parse_rgb_u24(input.color_hex),
        shading_rgb: parse_rgb_u24(input.shading_hex),
        has_border: input.has_border,
        alignment: input.alignment.to_owned(),
        space_before_px: ((before_pt as f32) * 0.35).clamp(2.0, 18.0),
        space_after_px: ((after_pt as f32) * 0.35).clamp(2.0, 18.0),
        summary_override: input.summary.map(str::to_owned),
    }
}

// --- GPUI Live Preview Renderers ---

pub(super) fn preview_card_shell(
    title: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    paper_content: AnyElement,
    tokens: &DocumentSurfaceTokens,
    cx: &App,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary.into()),
                ),
        )
        .child(
            div()
                .w_full()
                .p_2p5()
                .rounded_sm()
                .border_1()
                .border_color(tokens.page_border)
                .bg(tokens.paper_bg)
                .child(paper_content),
        )
        .into_any_element()
}

/// Computes full-width underline and strikethrough geometry for the Font preview overlay without
/// affecting layout box height across decoration toggles.
#[must_use]
pub(crate) fn compute_font_decorations(
    width_px: f32,
    height_px: f32,
    has_underline: bool,
    underline_style: &str,
    strike: bool,
    double_strike: bool,
) -> FontDecorationGeometry {
    let mut bars = Vec::new();
    let mut wave_points = Vec::new();
    if width_px <= 0.5 || height_px <= 0.5 {
        return FontDecorationGeometry { bars, wave_points };
    }

    if has_underline {
        let ul_y = (height_px - 4.0).max(2.0);
        match underline_style {
            "double" => {
                bars.push((0.0, ul_y - 1.5, width_px, 1.0));
                bars.push((0.0, ul_y + 1.0, width_px, 1.0));
            }
            "thick" => {
                bars.push((0.0, ul_y - 0.5, width_px, 2.0));
            }
            "dotted" => {
                let mut x = 0.0_f32;
                while x < width_px {
                    bars.push((x, ul_y, (width_px - x).min(1.5), 1.5));
                    x += 3.5;
                }
            }
            "dash" => {
                let mut x = 0.0_f32;
                while x < width_px {
                    bars.push((x, ul_y, (width_px - x).min(4.5), 1.0));
                    x += 7.5;
                }
            }
            "wave" => {
                let step = 3.0_f32;
                let mut x = 0.0_f32;
                let mut idx = 0_usize;
                while x < width_px {
                    let dy = if idx.is_multiple_of(2) { -1.25 } else { 1.25 };
                    wave_points.push((x, ul_y + dy));
                    x += step;
                    idx += 1;
                }
                let end_dy = if idx.is_multiple_of(2) { -1.25 } else { 1.25 };
                wave_points.push((width_px, ul_y + end_dy));
            }
            _ => {
                bars.push((0.0, ul_y, width_px, 1.0));
            }
        }
    }

    if double_strike {
        let mid_y = 2.0 + (height_px - 7.0).max(4.0) * 0.52;
        bars.push((0.0, mid_y - 2.0, width_px, 1.0));
        bars.push((0.0, mid_y + 1.5, width_px, 1.0));
    } else if strike {
        let mid_y = 2.0 + (height_px - 7.0).max(4.0) * 0.52;
        bars.push((0.0, mid_y - 0.5, width_px, 1.0));
    }

    FontDecorationGeometry { bars, wave_points }
}

/// Renders the live Font dialog preview card.
pub fn render_font_live_preview(st: &FontDialogState, cat: &Catalog, cx: &App) -> AnyElement {
    let spec = build_font_preview_spec(st, cat);
    let tokens = DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), false);
    let ink: Hsla = spec.color_rgb.map_or(tokens.caret, |c| rgb(c).into());
    let draw_px = if spec.subscript || spec.superscript {
        (spec.preview_px * 0.74).max(8.0)
    } else {
        spec.preview_px
    };
    let letter_gap = ((spec.letter_spacing_pt as f32) * 0.5).clamp(0.0, 8.0);
    let weight = if spec.bold {
        FontWeight::BOLD
    } else {
        FontWeight::NORMAL
    };

    let mut sample_box = div()
        .relative()
        .mt(px(spec.baseline_shift_px.max(0.0)))
        .mb(px((-spec.baseline_shift_px).max(0.0)))
        .when_some(spec.highlight_rgb, |d, hl| d.px_1().bg(rgb(hl)));

    if letter_gap > 0.25 {
        let chars = spec.sample_text.chars().map(|ch| {
            let s = ch.to_string();
            let char_px = if spec.small_caps && ch.is_alphabetic() {
                (draw_px * 0.85).max(8.0)
            } else {
                draw_px
            };
            let mut el = div()
                .font_family(SharedString::from(spec.family.clone()))
                .text_size(px(char_px))
                .font_weight(weight)
                .text_color(ink)
                .child(s);
            if spec.italic {
                el = el.italic();
            }
            el
        });
        sample_box = sample_box.child(h_flex().gap(px(letter_gap)).children(chars));
    } else {
        let text_px = if spec.small_caps {
            (draw_px * 0.85).max(8.0)
        } else {
            draw_px
        };
        let mut el = div()
            .font_family(SharedString::from(spec.family.clone()))
            .text_size(px(text_px))
            .font_weight(weight)
            .text_color(ink)
            .child(spec.sample_text.clone());
        if spec.italic {
            el = el.italic();
        }
        sample_box = sample_box.child(el);
    }

    let has_underline = spec.has_underline;
    let underline_style = spec.underline_style.clone();
    let strike = spec.strike;
    let double_strike = spec.double_strike;
    let overlay = canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let geom = compute_font_decorations(
                w,
                h,
                has_underline,
                &underline_style,
                strike,
                double_strike,
            );
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            for (bx, by, bw, bh) in geom.bars {
                window.paint_quad(fill(
                    Bounds::new(point(px(ox + bx), px(oy + by)), size(px(bw), px(bh))),
                    ink,
                ));
            }
            if geom.wave_points.len() >= 2 {
                let mut builder = PathBuilder::stroke(px(1.1));
                let first = geom.wave_points[0];
                builder.move_to(point(px(ox + first.0), px(oy + first.1)));
                for &(wx, wy) in &geom.wave_points[1..] {
                    builder.line_to(point(px(ox + wx), px(oy + wy)));
                }
                if let Ok(path) = builder.build() {
                    window.paint_path(path, ink);
                }
            }
        },
    )
    .absolute()
    .inset_0();

    // Fixed padding keeps the text baseline identical regardless of active decorations.
    let decorated = div()
        .relative()
        .pt(px(2.0))
        .pb(px(5.0))
        .child(sample_box)
        .child(overlay);

    let paper = h_flex()
        .w_full()
        .h(px(64.0))
        .items_center()
        .justify_center()
        .child(decorated)
        .into_any_element();
    let summary = format!("{} · {} pt", spec.family, format_num_trim(spec.size_pt));
    preview_card_shell(
        cat.translate("dialogs.preview"),
        summary,
        paper,
        &tokens,
        cx,
    )
}
