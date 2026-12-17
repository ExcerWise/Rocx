use super::*;

pub(super) fn build_image_size_wrap_section(
    st: &ImageDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let units = [
        (
            ImageDimensionUnit::Mm,
            ImageDimensionUnit::Mm.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Cm,
            ImageDimensionUnit::Cm.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Pt,
            ImageDimensionUnit::Pt.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::Px,
            ImageDimensionUnit::Px.suffix().to_owned(),
        ),
        (
            ImageDimensionUnit::In,
            ImageDimensionUnit::In.suffix().to_owned(),
        ),
    ];
    let w_unit = weak.clone();
    body.push(form_row(
        cat.translate("image.units"),
        render_dropdown_selector(
            "img-unit-dd",
            &units,
            st.unit,
            120.0,
            move |unit_val, window, app| {
                let _ = w_unit.update(app, |view, cx| {
                    view.dialog_host.image.set_unit(unit_val);
                    view.dialog_host.set_image_dimension_inputs(window, cx);
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let img_dim_kind = StepperValueKind::LengthInUnit {
        unit: st.unit.to_length_unit(),
        step_pt: image_unit_step_pt(st.unit),
        min_pt: 1.0,
        max_pt: 1584.0,
    };
    let img_sys = match st.unit {
        ImageDimensionUnit::In => MeasurementSystem::Imperial,
        _ => MeasurementSystem::Metric,
    };
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.imageProperties.widthLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.width",
                    kind: img_dim_kind,
                    system: img_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.imageProperties.heightLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.height",
                    kind: img_dim_kind,
                    system: img_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let w_lock = weak.clone();
    body.push(render_checkbox_line(
        "img-lock-ar",
        cat.translate("dialogs.imageProperties.lockAspectRatio"),
        st.lock_aspect_ratio,
        move |checked, _, app| {
            let _ = w_lock.update(app, |view, cx| {
                view.dialog_host.image.lock_aspect_ratio = *checked;
                if *checked {
                    view.dialog_host.image.sync_aspect_ratio_from_current();
                }
                cx.notify();
            });
        },
    ));
    let wraps = [
        ("inline", cat.translate("imageWrap.inline")),
        ("square", cat.translate("imageWrap.square")),
        ("tight", cat.translate("imageWrap.tight")),
        ("through", cat.translate("imageWrap.through")),
        ("topAndBottom", cat.translate("imageWrap.topAndBottom")),
        ("none", cat.translate("imageWrap.inFrontOfText")),
        ("behindText", cat.translate("imageWrap.behindText")),
    ];
    let selected_wrap = wraps
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.wrap_mode)
        .unwrap_or("inline");
    let w_wrap = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.imageProperties.textWrapping"),
        render_dropdown_selector(
            "img-wrap-dd",
            &wraps,
            selected_wrap,
            200.0,
            move |val, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.image.wrap_mode = val.to_owned();
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let w_fh = weak.clone();
    let w_fv = weak.clone();
    let tf_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "image.rot",
                kind: StepperValueKind::AngleDeg,
                system: MeasurementSystem::Metric,
                width_px: 138.0,
                cat,
            },
            cx,
        ))
        .child(
            option_pill_with_icon(
                "img-fh",
                IconName::FlipHorizontal2,
                cat.translate("imageTransform.flipHorizontal"),
                st.flip_h,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_fh.update(app, |v, cx| {
                    v.dialog_host.image.flip_h = !v.dialog_host.image.flip_h;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "img-fv",
                IconName::FlipVertical2,
                cat.translate("imageTransform.flipVertical"),
                st.flip_v,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_fv.update(app, |v, cx| {
                    v.dialog_host.image.flip_v = !v.dialog_host.image.flip_v;
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(form_row(cat.translate("image.rotationDeg"), tf_row, cx));
}

pub(super) fn build_image_crop_section(
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let crop_kind = StepperValueKind::Percent {
        step: 1.0,
        min: 0.0,
        max: 99.0,
    };
    body.push(form_grid_pair(
        form_row(
            cat.translate("imageProperties.cropLeft"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_l",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("imageProperties.cropRight"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_r",
                    kind: crop_kind,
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
    body.push(form_grid_pair(
        form_row(
            cat.translate("imageProperties.cropTop"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "image.crop_t",
                    kind: crop_kind,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("imageProperties.cropBottom"),
            render_numeric_stepper(
                host,
                weak,
                NumericStepperConfig {
                    key: "image.crop_b",
                    kind: crop_kind,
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

pub(super) fn build_image_metadata_section(
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let decorative = host.image.decorative;
    body.push(render_checkbox_line(
        "image-decorative",
        cat.translate("dialogs.imageProperties.markAsDecorative"),
        decorative,
        move |v, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.image.decorative = *v;
                cx.notify();
            });
        },
    ));
    body.push(form_row(
        cat.translate("dialogs.imageProperties.altText"),
        input_control_disabled(host, "image.alt", 280.0, decorative),
        cx,
    ));
    body.push(form_row(
        cat.translate("stylesDialog.styleName"),
        input_control(host, "image.title", 280.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("imageProperties.hyperlink"),
        input_control(host, "image.link", 280.0),
        cx,
    ));
}

pub(in super::super) fn build_hyperlink_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.hyperlink;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("hyperlinkPopup.displayTextPlaceholder"),
        input_control_full_width(host, "hyperlink.text"),
        cx,
    ));
    body.push(form_row(
        cat.translate("hyperlinkPopup.urlLabel"),
        input_control_full_width(host, "hyperlink.url"),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.bookmark.name"),
        input_control_full_width(host, "hyperlink.anchor"),
        cx,
    ));
    body.push(form_row(
        cat.translate("hyperlinkPopup.tooltip"),
        input_control_full_width(host, "hyperlink.tip"),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.hyperlink.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.hyperlink.validation_error = Some(err);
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

pub(in super::super) fn build_bookmark_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.bookmark;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.bookmark.name"),
        input_control(host, "bookmark.name", 260.0),
        cx,
    ));

    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .p_2p5();
    if st.existing.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.bookmark.empty")),
        );
    } else {
        for (idx, name) in st.existing.iter().enumerate() {
            let w_sel = weak.clone();
            let chosen = st.selected.as_deref() == Some(name.as_str());
            let name_owned = name.clone();
            list = list.child(
                option_pill(
                    SharedString::from(format!("bm-item-{idx}")),
                    name.clone(),
                    chosen,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        view.dialog_host.bookmark.selected = Some(name_owned.clone());
                        view.dialog_host.bookmark.name = name_owned.clone();
                        view.dialog_host
                            .set_input_text("bookmark.name", &name_owned, window, cx);
                        cx.notify();
                    });
                }),
            );
        }
    }
    body.push(
        div()
            .w_full()
            .h(px(160.0))
            .flex_shrink_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(list)
            .into_any_element(),
    );

    let w_add = weak.clone();
    let w_del = weak.clone();
    let w_close = weak;
    let action_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_flex_end()
        .gap_2()
        .child({
            let can_add = st.can_add();
            super::super::option_pill_with_icon_and_mnemonic(
                "bm-add-btn",
                IconName::BookmarkPlus,
                Some('A'),
                &cat.translate("dialogs.bookmark.add"),
                can_add,
                cx,
            )
            .disabled(!can_add)
            .on_click(move |_, window, app| {
                let _ = w_add.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.bookmark.add_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.bookmark.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            })
        })
        .child(
            super::super::option_pill_with_icon_and_mnemonic(
                "bm-del-btn",
                IconName::Trash,
                Some('D'),
                &cat.translate("dialogs.bookmark.delete"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_del.update(app, |view, cx| {
                    if let Some(cmd) = view.dialog_host.bookmark.delete_command() {
                        match apply_dialog_commands(view, &[cmd], window, cx) {
                            Ok(()) => {
                                view.dialog_host.bookmark =
                                    BookmarkDialogState::from_session(&view.state.session);
                                let next_name = view.dialog_host.bookmark.name.clone();
                                view.dialog_host.set_input_text(
                                    "bookmark.name",
                                    &next_name,
                                    window,
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.dialog_host.bookmark.validation_error = Some(err);
                            }
                        }
                    }
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(action_row);

    let footer = super::super::dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}
