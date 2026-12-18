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

    items.push(form_row(
        cat.translate("table.borders.styleAriaLabel"),
        crate::ui::dialogs::formatting_dialogs::border_style_options(
            "sfmt-border",
            &b.brush_style,
            move |val, v, _| {
                mutate_host_target(v, target, |t| t.format.borders.brush_style = val.to_owned())
            },
            cat,
            cx,
            weak,
            [
                ("dashDotStroked", "Dash Dot".to_owned()),
                ("triple", "Triple".to_owned()),
                ("thickThinSmallGap", "Thick Thin".to_owned()),
            ],
        ),
        cx,
    ));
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
    let w_wd = weak.clone();
    items.push(form_grid_pair(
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
        form_row(
            cat.translate("stylesDialog.fmtBorder.paddingPt"),
            input_control(host, "style_fmt.bdr_space", 98.),
            cx,
        ),
        cx,
    ));
    for (key, label, current, swatches) in [
        (
            "style_fmt.bdr_color",
            "table.borderColor",
            &b.brush_color,
            text_color_swatches(),
        ),
        (
            "style_fmt.shd_fill",
            "desktop.paragraphShading",
            &b.shading_fill,
            shading_color_swatches(),
        ),
    ] {
        let select = weak.clone();
        let more = weak.clone();
        let initial = current.clone();
        let selector = crate::ui::dialogs::color_picker::render_dialog_color_selector(
            key,
            current,
            swatches,
            cat,
            move |hex, window, app| {
                let _ = select.update(app, |v, cx| {
                    apply_style_fmt_input(&mut v.dialog_host, key, hex.clone(), cx);
                    v.dialog_host.set_input_text(key, &hex, window, cx);
                });
            },
            move |window, app| {
                let _ = more.update(app, |v, cx| {
                    let ret = target.to_active_dialog();
                    v.dialog_host.pending_preserve_dialog = Some(ret);
                    v.open_color_picker_dialog(
                        crate::ui::dialogs::color_picker::ColorPickerTarget::DialogField {
                            return_dialog: ret,
                            field_key: key,
                        },
                        Some(initial.clone()),
                        window,
                        cx,
                    );
                });
            },
            cx,
        );
        items.push(form_row(
            cat.translate(label),
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .items_center()
                .child(selector)
                .child(input_control(host, key, 98.))
                .into_any_element(),
            cx,
        ));
    }
    if kind != StyleKind::Character {
        items.push(build_per_edge_border_box(target, b, weak, cat, cx));
    }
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
