use super::*;

pub(in super::super) fn build_border_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    kind: StyleKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let preset = b.preset_kind(kind);

    let w_none = weak.clone();
    let w_box = weak.clone();
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.setting"),
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                option_pill(
                    "sfmt-bdr-none",
                    cat.translate("dialogs.paragraph.specialNone"),
                    preset == StyleBorderPreset::None,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_none.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.apply_none();
                            *t.validation_error = None;
                        });
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill(
                    "sfmt-bdr-box",
                    cat.translate("stylesDialog.fmtBorder.box"),
                    preset == StyleBorderPreset::Box,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_box.update(app, |v, cx| {
                        let c = catalog(v.state.session.locale());
                        mutate_host_target(v, target, |t| {
                            if let Err(e) = t.format.borders.apply_box(t.kind, c) {
                                *t.validation_error = Some(e);
                            } else {
                                *t.validation_error = None;
                            }
                        });
                        cx.notify();
                    });
                }),
            )
            .child(option_pill(
                "sfmt-bdr-custom",
                cat.translate("stylesDialog.fmtBorder.custom"),
                preset == StyleBorderPreset::Custom,
                cx,
            ))
            .into_any_element(),
        cx,
    ));

    let style_opts = [
        (
            "single".to_owned(),
            cat.translate("stylesDialog.fmtBorder.single"),
        ),
        (
            "double".to_owned(),
            cat.translate("stylesDialog.fmtBorder.double"),
        ),
        (
            "dotted".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dotted"),
        ),
        (
            "dashed".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dashed"),
        ),
        ("dashDotStroked".to_owned(), "Dash Dot".to_owned()),
        ("triple".to_owned(), "Triple".to_owned()),
        ("thickThinSmallGap".to_owned(), "Thick Thin".to_owned()),
    ];
    let width_opts = [
        ("2".to_owned(), "0.25 pt".to_owned()),
        ("4".to_owned(), "0.5 pt".to_owned()),
        ("6".to_owned(), "0.75 pt".to_owned()),
        ("8".to_owned(), "1 pt".to_owned()),
        ("12".to_owned(), "1.5 pt".to_owned()),
        ("18".to_owned(), "2.25 pt".to_owned()),
        ("24".to_owned(), "3 pt".to_owned()),
        ("36".to_owned(), "4.5 pt".to_owned()),
        ("48".to_owned(), "6 pt".to_owned()),
    ];
    let w_st = weak.clone();
    let w_wd = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushStyle"),
            render_str_dropdown(
                "sfmt-bdr-style",
                &style_opts,
                &b.brush_style,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_st.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.brush_style = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushWidth"),
            render_str_dropdown(
                "sfmt-bdr-width",
                &width_opts,
                &b.brush_width_eighths.to_string(),
                160.0,
                move |next, _, app| {
                    if let Ok(w) = next.parse::<u32>() {
                        let _ = w_wd.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.borders.brush_width_eighths = w;
                            });
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushColor"),
            input_control_full_width(host, "style_fmt.bdr_color"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.paddingPt"),
            input_control_full_width(host, "style_fmt.bdr_space"),
            cx,
        ),
        cx,
    ));

    if kind != StyleKind::Character {
        items.push(build_per_edge_border_box(target, b, weak, cat, cx));
    }

    let mut shd_swatches = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1();
    for (idx, sw) in shading_color_swatches().iter().take(6).enumerate() {
        let w_sw = weak.clone();
        let hex = sw.payload.to_owned();
        let active = b.shading_fill.eq_ignore_ascii_case(&hex);
        shd_swatches = shd_swatches.child(
            option_pill(
                SharedString::from(format!("sfmt-shd-{idx}")),
                cat.translate(sw.label_key),
                active,
                cx,
            )
            .on_click(move |_, window, app| {
                let hex_val = hex.clone();
                let _ = w_sw.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.borders.shading_fill = hex_val.clone();
                        t.format.borders.dirty = true;
                    });
                    v.dialog_host
                        .set_input_text("style_fmt.shd_fill", &hex_val, window, cx);
                    cx.notify();
                });
            }),
        );
    }
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.shading"),
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(input_control(host, "style_fmt.shd_fill", 96.0))
            .child(shd_swatches)
            .into_any_element(),
        cx,
    ));

    items
}

pub(in super::super) fn build_per_edge_border_box(
    target: StyleEditorHostKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let edge_btn = |edge: &'static str, key: &'static str| -> AnyElement {
        let w = weak.clone();
        let on = b.edge_ref(edge).is_some();
        let hint = b
            .edge_ref(edge)
            .map(|e| {
                format!(
                    "{} ({}px)",
                    cat.translate(key),
                    (e.size_eighths_pt / 4).max(1)
                )
            })
            .unwrap_or_else(|| cat.translate(key));
        option_pill(
            SharedString::from(format!("sfmt-edge-{edge}")),
            hint,
            on,
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w.update(app, |v, cx| {
                let c = catalog(v.state.session.locale());
                mutate_host_target(v, target, |t| {
                    if let Err(e) = t.format.borders.toggle_or_paint_edge(edge, c) {
                        *t.validation_error = Some(e);
                    } else {
                        *t.validation_error = None;
                    }
                });
                cx.notify();
            });
        })
        .into_any_element()
    };

    let edge_color = |opt: Option<&StyleBorderEdgeDraft>| -> gpui_kit::Hsla {
        match opt {
            Some(e) => {
                let rgb = u32::from_str_radix(&e.color, 16).unwrap_or(0x111827);
                gpui_kit::rgb(rgb).into()
            }
            None => cx.theme().border,
        }
    };
    let preview_box = div()
        .w(px(170.0))
        .h(px(64.0))
        .rounded(px(4.0))
        .border_t(px(if b.top.is_some() { 3.0 } else { 1.0 }))
        .border_b(px(if b.bottom.is_some() { 3.0 } else { 1.0 }))
        .border_l(px(if b.left.is_some() { 3.0 } else { 1.0 }))
        .border_r(px(if b.right.is_some() { 3.0 } else { 1.0 }))
        .border_color(edge_color(
            b.top
                .as_ref()
                .or(b.bottom.as_ref())
                .or(b.left.as_ref())
                .or(b.right.as_ref()),
        ))
        .bg(u32::from_str_radix(&b.shading_fill, 16)
            .map(|c| gpui_kit::rgb(c).into())
            .unwrap_or_else(|_| cx.theme().background))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(cat.translate("stylesDialog.previewSample"));

    v_flex()
        .w_full()
        .gap_2()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("stylesDialog.fmtBorder.perEdgeHint")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .child(edge_btn("top", "stylesDialog.fmtBorder.top")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_center()
                .gap_3()
                .child(edge_btn("left", "stylesDialog.fmtBorder.left"))
                .child(preview_box)
                .child(edge_btn("right", "stylesDialog.fmtBorder.right")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .gap_2()
                .child(edge_btn("bottom", "stylesDialog.fmtBorder.bottom"))
                .child(edge_btn("between", "stylesDialog.fmtBorder.between"))
                .child(edge_btn("bar", "stylesDialog.fmtBorder.bar")),
        )
        .into_any_element()
}
