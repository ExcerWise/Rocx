use super::*;

pub(in super::super) fn build_frame_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    frame: &StyleFrameDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let w_en = weak.clone();
    let w_rm = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .child(render_checkbox_line(
                "sfmt-frame-en",
                cat.translate("stylesDialog.fmtFrame.enable"),
                frame.enabled,
                move |checked, _, app| {
                    let _ = w_en.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.frame.enabled = *checked;
                        });
                        cx.notify();
                    });
                },
            ))
            .child(
                Button::new("sfmt-frame-remove")
                    .small()
                    .outline()
                    .disabled(!frame.enabled)
                    .label(cat.translate("stylesDialog.fmtFrame.removeFrame"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.frame.remove_frame();
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    if !frame.enabled {
        return items;
    }

    let wrap_opts = [
        (
            "auto".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapAuto"),
        ),
        (
            "around".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapAround"),
        ),
        (
            "notBeside".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapNotBeside"),
        ),
        (
            "none".to_owned(),
            cat.translate("dialogs.paragraph.specialNone"),
        ),
    ];
    let hrule_opts = [
        (
            "auto".to_owned(),
            cat.translate("stylesDialog.fmtFrame.hRuleAuto"),
        ),
        (
            "atLeast".to_owned(),
            cat.translate("dialogs.paragraph.ruleAtLeast"),
        ),
        (
            "exact".to_owned(),
            cat.translate("dialogs.paragraph.ruleExactly"),
        ),
    ];
    let w_wr = weak.clone();
    let w_hr = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.wrapping"),
            render_str_dropdown(
                "sfmt-frame-wrap",
                &wrap_opts,
                &frame.wrap,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_wr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.wrap = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.heightRule"),
            render_str_dropdown(
                "sfmt-frame-hrule",
                &hrule_opts,
                &frame.h_rule,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_hr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_rule = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.width"),
            input_control_full_width(host, "style_fmt.frame_w"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.height"),
            input_control_full_width(host, "style_fmt.frame_h"),
            cx,
        ),
        cx,
    ));

    let anchor_opts = [
        (
            "text".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorText"),
        ),
        (
            "margin".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorMargin"),
        ),
        (
            "page".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorPage"),
        ),
    ];
    let w_ha = weak.clone();
    let w_va = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hAnchor"),
            render_str_dropdown(
                "sfmt-frame-hanc",
                &anchor_opts,
                &frame.h_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ha.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vAnchor"),
            render_str_dropdown(
                "sfmt-frame-vanc",
                &anchor_opts,
                &frame.v_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_va.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.v_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hPos"),
            input_control_full_width(host, "style_fmt.frame_x"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vPos"),
            input_control_full_width(host, "style_fmt.frame_y"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hSpace"),
            input_control_full_width(host, "style_fmt.frame_hspace"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vSpace"),
            input_control_full_width(host, "style_fmt.frame_vspace"),
            cx,
        ),
        cx,
    ));

    let w_lock = weak.clone();
    items.push(render_checkbox_line(
        "sfmt-frame-lock",
        cat.translate("stylesDialog.fmtFrame.lockAnchor"),
        frame.anchor_lock,
        move |checked, _, app| {
            let _ = w_lock.update(app, |v, cx| {
                mutate_host_target(v, target, |t| t.format.frame.anchor_lock = *checked);
                cx.notify();
            });
        },
    ));
    items
}
