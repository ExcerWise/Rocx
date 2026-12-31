use super::*;

pub(super) fn supported_stylistic_sets_mask(caps: Option<&FontCapabilities>) -> u32 {
    let mut mask = 0u32;
    let Some(caps) = caps else {
        return 0;
    };
    for feat in &caps.open_type_features {
        if let Ok(tag) = std::str::from_utf8(&feat.tag)
            && let Some(rest) = tag.strip_prefix("ss")
            && let Ok(num) = rest.parse::<u32>()
            && (1..=20).contains(&num)
        {
            mask |= 1u32 << (num - 1);
        }
    }
    mask
}

pub(super) fn build_font_stylistic_sets_grid(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supported_mask = supported_stylistic_sets_mask(st.capabilities.as_ref());
    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for idx in 1u32..=20 {
        let bit = 1u32 << (idx - 1);
        let active = (st.stylistic_sets & bit) != 0;
        let supported = (supported_mask & bit) != 0;
        let tag = format!("ss{idx:02}");
        let label = if supported {
            format!("{tag} •")
        } else {
            tag.clone()
        };
        let w = weak.clone();
        let pill = option_pill(format!("font-ss-{idx:02}"), label, active, cx)
            .when(supported && !active, |p| {
                p.border_color(cx.theme().accent.opacity(0.65))
            })
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.font.stylistic_sets ^= bit;
                    cx.notify();
                });
            });
        grid = grid.child(pill);
    }
    form_row(
        cat.translate("dialogs.font.stylisticSets"),
        grid.into_any_element(),
        cx,
    )
}

pub(super) fn axis_effective_value(coords: &[FontVariationCoord], axis: &VariableAxisInfo) -> f32 {
    coords
        .iter()
        .find(|c| c.tag == axis.tag)
        .map_or(axis.default_value, |c| c.value)
        .clamp(axis.min_value, axis.max_value)
}

pub(super) fn set_axis_value(
    coords: &mut Vec<FontVariationCoord>,
    axis: &VariableAxisInfo,
    next_val: f32,
) {
    let clamped = next_val.clamp(axis.min_value, axis.max_value);
    if let Ok(coord) = FontVariationCoord::new(axis.tag, clamped) {
        if let Some(existing) = coords.iter_mut().find(|c| c.tag == axis.tag) {
            *existing = coord;
        } else if coords.len() < MAX_VARIATION_AXES {
            coords.push(coord);
        }
    }
}

pub(super) fn build_font_variable_axes_section(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let Some(caps) = st.capabilities.as_ref() else {
        body.push(render_static_font_note(cat, cx));
        return;
    };
    if caps.variation_axes.is_empty() {
        body.push(render_static_font_note(cat, cx));
        return;
    }
    if !caps.named_instances.is_empty() {
        let inst_presets: Vec<(usize, String)> = caps
            .named_instances
            .iter()
            .enumerate()
            .map(|(idx, inst)| (idx, inst.name.clone()))
            .collect();
        let matched_idx = caps
            .named_instances
            .iter()
            .position(|inst| inst.coords == st.variation_values)
            .unwrap_or(usize::MAX);
        let (labels, selected_idx) = dropdown_presets_with_custom(
            &inst_presets,
            &matched_idx,
            &cat.translate("dialogs.caption.labelOther"),
        );
        let instances_coords: Vec<Vec<FontVariationCoord>> = caps
            .named_instances
            .iter()
            .map(|inst| inst.coords.clone())
            .collect();
        let w = weak.clone();
        body.push(form_row(
            cat.translate("dialogs.font.namedInstances"),
            render_dropdown_index_selector(
                "font-inst-dd",
                &labels,
                Some(selected_idx),
                200.0,
                move |idx, _, app| {
                    if let Some(coords) = instances_coords.get(idx) {
                        let next_coords = coords.clone();
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.font.variation_values = next_coords.clone();
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ));
    }

    let w_reset = weak.clone();
    let header_row = h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .child(
            Button::new("font-reset-axes")
                .outline()
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.font.resetAxes"))
                .on_click(move |_, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        view.dialog_host.font.variation_values.clear();
                        cx.notify();
                    });
                }),
        )
        .into_any_element();
    body.push(header_row);

    for (idx, axis) in caps.variation_axes.iter().enumerate() {
        body.push(build_variable_axis_row(idx, st, axis, weak.clone(), cx));
    }
}

pub(super) fn render_static_font_note(cat: &Catalog, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .px_2p5()
        .py_2()
        .rounded_md()
        .bg(cx.theme().secondary)
        .child(lucide_15_icon(IconName::SlidersHorizontal).text_color(cx.theme().muted_foreground))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.font.staticFontNote")),
        )
        .into_any_element()
}

pub(super) fn build_variable_axis_row(
    idx: usize,
    st: &FontDialogState,
    axis: &VariableAxisInfo,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let cur = axis_effective_value(&st.variation_values, axis);
    let span = (axis.max_value - axis.min_value).max(0.001);
    let step = if span >= 100.0 {
        25.0
    } else if span >= 10.0 {
        5.0
    } else {
        0.5
    };
    let ratio = ((cur - axis.min_value) / span).clamp(0.0, 1.0);
    let tag_str = String::from_utf8_lossy(&axis.tag).into_owned();
    let val_label = if (cur - cur.round()).abs() < 0.05 {
        format!("{cur:.0}")
    } else {
        format!("{cur:.1}")
    };

    let ax_dec = axis.clone();
    let w_dec = weak.clone();
    let ax_inc = axis.clone();
    let w_inc = weak;

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(120.0))
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(format!("{} ({tag_str})", axis.name)),
        )
        .child(
            Button::new(SharedString::from(format!("font-axis-dec-{idx}")))
                .outline()
                .icon(lucide_15_icon(IconName::Minus))
                .on_click(move |_, _, app| {
                    let _ = w_dec.update(app, |view, cx| {
                        let c =
                            axis_effective_value(&view.dialog_host.font.variation_values, &ax_dec);
                        set_axis_value(
                            &mut view.dialog_host.font.variation_values,
                            &ax_dec,
                            c - step,
                        );
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_1()
                .h(px(6.0))
                .rounded_full()
                .bg(cx.theme().border)
                .overflow_hidden()
                .child(div().h_full().w(px(140.0 * ratio)).bg(cx.theme().accent)),
        )
        .child(
            Button::new(SharedString::from(format!("font-axis-inc-{idx}")))
                .outline()
                .icon(lucide_15_icon(IconName::Plus))
                .on_click(move |_, _, app| {
                    let _ = w_inc.update(app, |view, cx| {
                        let c =
                            axis_effective_value(&view.dialog_host.font.variation_values, &ax_inc);
                        set_axis_value(
                            &mut view.dialog_host.font.variation_values,
                            &ax_inc,
                            c + step,
                        );
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .w(px(56.0))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(val_label),
        )
        .into_any_element()
}

pub(super) fn build_font_toggle_row(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak.clone();
    let w5 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-bold")),
                IconName::Bold,
                cat.translate("formattingBar.bold"),
                st.bold,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w1.update(app, |v, cx| {
                    target.update_font(v, |f| f.bold = !f.bold);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-italic")),
                IconName::Italic,
                cat.translate("formattingBar.italic"),
                st.italic,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w2.update(app, |v, cx| {
                    target.update_font(v, |f| f.italic = !f.italic);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-strike")),
                IconName::Strikethrough,
                cat.translate("formattingBar.strikethrough"),
                st.strike,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w3.update(app, |v, cx| {
                    target.update_font(v, |f| f.strike = !f.strike);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-sub")),
                IconName::Subscript,
                cat.translate("formattingBar.subscript"),
                st.subscript,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w4.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.subscript = !f.subscript;
                        if f.subscript {
                            f.superscript = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-sup")),
                IconName::Superscript,
                cat.translate("formattingBar.superscript"),
                st.superscript,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w5.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.superscript = !f.superscript;
                        if f.superscript {
                            f.subscript = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

pub(super) fn build_font_effects_row(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-double-strike")),
                IconName::Strikethrough,
                cat.translate("dialogs.font.doubleStrike"),
                st.double_strike,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w1.update(app, |v, cx| {
                    target.update_font(v, |f| f.double_strike = !f.double_strike);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-all-caps")),
                IconName::ALargeSmall,
                cat.translate("dialogs.font.allCaps"),
                st.all_caps,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w2.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.all_caps = !f.all_caps;
                        if f.all_caps {
                            f.small_caps = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-small-caps")),
                IconName::ALargeSmall,
                cat.translate("dialogs.font.smallCaps"),
                st.small_caps,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w3.update(app, |v, cx| {
                    target.update_font(v, |f| {
                        f.small_caps = !f.small_caps;
                        if f.small_caps {
                            f.all_caps = false;
                        }
                    });
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

pub(crate) const fn line_stroke_geometry(pattern: LineStrokePattern) -> LineStrokeGeometry {
    match pattern {
        LineStrokePattern::Solid => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Double => LineStrokeGeometry {
            y_fracs_hundredths: &[32, 68],
            thickness_tenths_px: 15,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Thick => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 40,
            segments_hundredths: STROKE_SEG_FULL,
        },
        LineStrokePattern::Dashed => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DASHED,
        },
        LineStrokePattern::Dotted => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DOTTED,
        },
        LineStrokePattern::DashDot => LineStrokeGeometry {
            y_fracs_hundredths: &[50],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_DASHDOT,
        },
        LineStrokePattern::Underscore => LineStrokeGeometry {
            y_fracs_hundredths: &[72],
            thickness_tenths_px: 20,
            segments_hundredths: STROKE_SEG_FULL,
        },
    }
}

pub(crate) fn underline_stroke_pattern(val: &str) -> Option<LineStrokePattern> {
    match val {
        "none" => None,
        "double" => Some(LineStrokePattern::Double),
        "thick" => Some(LineStrokePattern::Thick),
        "dotted" => Some(LineStrokePattern::Dotted),
        "dash" | "dashed" => Some(LineStrokePattern::Dashed),
        _ => Some(LineStrokePattern::Solid),
    }
}

pub(crate) fn tab_leader_stroke_pattern(val: &str) -> Option<LineStrokePattern> {
    match val {
        "none" => None,
        "dot" => Some(LineStrokePattern::Dotted),
        "hyphen" => Some(LineStrokePattern::Dashed),
        _ => Some(LineStrokePattern::Underscore),
    }
}

pub(in crate::ui) fn border_style_stroke_pattern(val: &str) -> LineStrokePattern {
    match val {
        "double" => LineStrokePattern::Double,
        "dashed" => LineStrokePattern::Dashed,
        "dotted" => LineStrokePattern::Dotted,
        "thick" => LineStrokePattern::Thick,
        _ => LineStrokePattern::Solid,
    }
}

pub(crate) const fn shape_dash_stroke_pattern(dash: ShapeStrokeDash) -> LineStrokePattern {
    match dash {
        ShapeStrokeDash::Solid => LineStrokePattern::Solid,
        ShapeStrokeDash::Dash => LineStrokePattern::Dashed,
        ShapeStrokeDash::Dot => LineStrokePattern::Dotted,
        ShapeStrokeDash::DashDot => LineStrokePattern::DashDot,
    }
}

pub(crate) const fn insert_table_border_preset_icon(preset: InsertTableBorderPreset) -> IconName {
    match preset {
        InsertTableBorderPreset::All => IconName::Grid2x2,
        InsertTableBorderPreset::Box => IconName::Square,
        InsertTableBorderPreset::None => IconName::Ban,
    }
}

pub(in crate::ui) fn paint_line_stroke_pattern(
    pattern: LineStrokePattern,
    color: Hsla,
) -> AnyElement {
    let geom = line_stroke_geometry(pattern);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = f32::from(bounds.origin.x) + 4.0;
            let total_w = (f32::from(bounds.size.width) - 8.0).max(8.0);
            let stroke_h = f32::from(geom.thickness_tenths_px) / 10.0;
            let h = px(stroke_h);
            for &y_frac in geom.y_fracs_hundredths {
                let y_center = f32::from(bounds.origin.y)
                    + f32::from(bounds.size.height) * (f32::from(y_frac) / 100.0);
                let y = px(y_center - stroke_h * 0.5);
                for &(s, e) in geom.segments_hundredths {
                    let seg_x = x0 + total_w * (f32::from(s) / 100.0);
                    let seg_w = (total_w * (f32::from(e - s) / 100.0)).max(2.0);
                    window.paint_quad(fill(
                        Bounds::new(point(px(seg_x), y), size(px(seg_w), h)),
                        color,
                    ));
                }
            }
        },
    )
    .size_full()
    .into_any_element()
}

pub(in crate::ui) fn painted_stroke_option_pill(
    id: impl Into<gpui_kit::ElementId>,
    pattern: LineStrokePattern,
    tooltip_label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    let label: SharedString = tooltip_label.into();
    let fg = if selected {
        cx.theme().primary_foreground
    } else {
        cx.theme().foreground
    };
    let btn = Button::new(id)
        .small()
        .border_1()
        .w(px(38.0))
        .h(super::super::dialog_input_height())
        .p_0()
        .tooltip(label.clone())
        .accessibility_label(label)
        .child(paint_line_stroke_pattern(pattern, fg));
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

pub(super) fn render_border_style_pills(
    id_prefix: &str,
    selected_style: &str,
    on_select: impl Fn(&'static str, &mut AppWorkspaceView, &mut Context<AppWorkspaceView>)
    + Clone
    + 'static,
    cat: &Catalog,
    cx: &App,
    weak: &WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    border_style_options(id_prefix, selected_style, on_select, cat, cx, weak, [])
}

pub(in super::super) fn border_style_options(
    id_prefix: &str,
    selected_style: &str,
    on_select: impl Fn(&'static str, &mut AppWorkspaceView, &mut Context<AppWorkspaceView>)
    + Clone
    + 'static,
    cat: &Catalog,
    cx: &App,
    weak: &WeakEntity<AppWorkspaceView>,
    extra: impl IntoIterator<Item = (&'static str, String)>,
) -> AnyElement {
    let styles = [
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
        ("thick", cat.translate("table.borderStyles.thick")),
    ];
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (val, label) in styles.into_iter().chain(extra) {
        let w = weak.clone();
        let cb = on_select.clone();
        row = row.child(
            painted_stroke_option_pill(
                SharedString::from(format!("{id_prefix}-{val}")),
                border_style_stroke_pattern(val),
                label,
                selected_style == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    cb(val, view, cx);
                    cx.notify();
                });
            }),
        );
    }
    row.into_any_element()
}

pub(super) fn render_border_width_preset_dropdown(
    id: impl Into<gpui_kit::ElementId>,
    width_eighths_pt: u32,
    on_select: impl Fn(u32, &mut AppWorkspaceView, &mut Window, &mut Context<AppWorkspaceView>)
    + 'static,
    cat: &Catalog,
    cx: &App,
    weak: WeakEntity<AppWorkspaceView>,
) -> AnyElement {
    let widths = [
        (4u32, cat.translate("table.borderWidths.halfPt")),
        (8, cat.translate("table.borderWidths.onePt")),
        (12, cat.translate("table.borderWidths.oneHalfPt")),
        (16, cat.translate("table.borderWidths.twoPt")),
        (24, cat.translate("table.borderWidths.threePt")),
    ];
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &widths,
        &width_eighths_pt,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let preset_vals: Vec<u32> = widths.iter().map(|(e, _)| *e).collect();
    render_dropdown_index_selector(
        id,
        &labels,
        Some(selected_idx),
        124.0,
        move |idx, window, app| {
            if let Some(&eighths) = preset_vals.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    on_select(eighths, view, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    )
}

pub(super) fn build_underline_selector(
    target: FontEditorTarget,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            "ul-none",
            "none",
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (
            "ul-single",
            "single",
            cat.translate("revisions.formattingDetails.single"),
        ),
        (
            "ul-double",
            "double",
            cat.translate("revisions.formattingDetails.double"),
        ),
        (
            "ul-thick",
            "thick",
            cat.translate("table.borderStyles.thick"),
        ),
        (
            "ul-dotted",
            "dotted",
            cat.translate("table.borderStyles.dotted"),
        ),
        (
            "ul-dash",
            "dash",
            cat.translate("table.borderStyles.dashed"),
        ),
    ];
    let pfx = target.prefix();
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in items {
        let w = weak.clone();
        let id = SharedString::from(format!("{pfx}-{suffix}"));
        let selected = st.underline == val;
        let btn = match underline_stroke_pattern(val) {
            None => icon_only_option_pill(id, IconName::Ban, label, selected, cx),
            Some(pattern) => painted_stroke_option_pill(id, pattern, label, selected, cx),
        };
        row = row.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                target.update_font(view, |f| f.underline = val.to_owned());
                cx.notify();
            });
        }));
    }
    row.into_any_element()
}
