use super::*;

pub(super) fn smartart_layout_entries()
-> [(rocx_contracts::SmartArtLayoutKind, &'static str, IconName); 11] {
    [
        (
            rocx_contracts::SmartArtLayoutKind::BasicBlockList,
            "dialogs.smartArt.layoutList",
            IconName::List,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicProcess,
            "dialogs.smartArt.layoutProcess",
            IconName::ArrowRight,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::ChevronProcess,
            "dialogs.smartArt.layoutChevronProcess",
            IconName::ChevronsRight,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicCycle,
            "dialogs.smartArt.layoutCycle",
            IconName::RotateCw,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::Hierarchy,
            "dialogs.smartArt.layoutHierarchy",
            IconName::ListTree,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::OrgChart,
            "dialogs.smartArt.layoutOrgChart",
            IconName::GitMerge,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicMatrix,
            "dialogs.smartArt.layoutMatrix",
            IconName::Grid3x3,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::BasicPyramid,
            "dialogs.smartArt.layoutPyramid",
            IconName::ChevronUp,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::RadialVenn,
            "dialogs.smartArt.layoutRadialVenn",
            IconName::GitCompareArrows,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::PictureAccentList,
            "dialogs.smartArt.layoutPictureAccentList",
            IconName::Image,
        ),
        (
            rocx_contracts::SmartArtLayoutKind::VerticalTimeline,
            "dialogs.smartArt.layoutVerticalTimeline",
            IconName::ListChevronsUpDown,
        ),
    ]
}

pub(super) fn smartart_palette_entries()
-> [(rocx_contracts::SmartArtColorPalette, &'static str, [u32; 3]); 6] {
    [
        (
            rocx_contracts::SmartArtColorPalette::Accent1,
            "dialogs.smartArt.paletteAccent1",
            [0x4472C4, 0x8FAADC, 0x2F5597],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Colorful,
            "dialogs.smartArt.paletteColorful",
            [0x4472C4, 0xED7D31, 0x70AD47],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Accent2,
            "dialogs.smartArt.paletteAccent2",
            [0xED7D31, 0xF4B183, 0xC55A11],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Accent3,
            "dialogs.smartArt.paletteAccent3",
            [0x70AD47, 0xA9D18E, 0x548235],
        ),
        (
            rocx_contracts::SmartArtColorPalette::Monochrome,
            "dialogs.smartArt.paletteMonochrome",
            [0x595959, 0x8C8C8C, 0x262626],
        ),
        (
            rocx_contracts::SmartArtColorPalette::HighContrast,
            "dialogs.smartArt.paletteHighContrast",
            [0x000000, 0x0000FF, 0xFFFF00],
        ),
    ]
}

#[must_use]
pub(in super::super) fn smartart_layout_card_descriptors(
    cat: &Catalog,
) -> Vec<SmartArtLayoutCardDescriptor> {
    smartart_layout_entries()
        .into_iter()
        .map(|(kind, label_key, icon)| SmartArtLayoutCardDescriptor {
            kind,
            id: format!("sa-lay-{}", kind.as_id_str()),
            label: cat.translate(label_key),
            icon,
        })
        .collect()
}

pub(super) fn build_smartart_layout_grid(
    selected: rocx_contracts::SmartArtLayoutKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for card in smartart_layout_card_descriptors(cat) {
        let w = weak.clone();
        let kind = card.kind;
        let is_sel = selected == kind;
        row = row.child(
            div()
                .id(SharedString::from(card.id))
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if is_sel {
                    cx.theme().primary.opacity(0.08)
                } else {
                    cx.theme().background
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(card.icon))
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .child(card.label),
                )
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.layout = kind;
                        view.dialog_host.smart_art.validation_error = None;
                        view.refresh_smartart_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }
    v_flex()
        .gap_1p5()
        .w_full()
        .child(section_heading(
            cat.translate("dialogs.smartArt.layout"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

pub(super) fn build_smartart_palette_row(
    selected: rocx_contracts::SmartArtColorPalette,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (palette, label_key, dots) in smartart_palette_entries() {
        let w = weak.clone();
        let id = SharedString::from(format!("sa-pal-{}", palette.as_id_str()));
        let is_sel = selected == palette;
        let mut swatch_dots = h_flex().flex_row_dir(cx).gap_0p5();
        for c in dots {
            swatch_dots = swatch_dots.child(
                div()
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded_full()
                    .bg(gpui_kit::rgb(c)),
            );
        }
        row = row.child(
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .bg(if is_sel {
                    cx.theme().secondary
                } else {
                    cx.theme().background
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(swatch_dots)
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .child(cat.translate(label_key)),
                )
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.palette = palette;
                        view.dialog_host.smart_art.validation_error = None;
                        view.refresh_smartart_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }
    v_flex()
        .gap_1p5()
        .w_full()
        .child(section_heading(
            cat.translate("dialogs.smartArt.colorPalette"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

pub(super) fn smartart_action_btn<F>(
    id: &'static str,
    icon: IconName,
    label: String,
    disabled: bool,
    weak: WeakEntity<AppWorkspaceView>,
    op: F,
) -> Button
where
    F: Fn(&mut SmartArtDialogState) -> bool + 'static,
{
    Button::new(id)
        .outline()
        .small()
        .disabled(disabled)
        .icon(lucide_15_icon(icon))
        .label(label)
        .on_click(move |_, window, app| {
            let _ = weak.update(app, |view, cx| {
                if op(&mut view.dialog_host.smart_art) {
                    view.dialog_host.smart_art.validation_error = None;
                    view.dialog_host.sync_smartart_label_input(window, cx);
                    view.refresh_smartart_dialog_preview();
                    cx.notify();
                }
            });
        })
}

pub(super) fn build_smartart_tree_toolbar(
    st: &SmartArtDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let at_cap = smartart_total_nodes(&st.nodes) >= rocx_store::MAX_SMARTART_NODES;
    let no_sel = st.selected_node_id.is_none();
    let only_one_root =
        st.nodes.len() <= 1 && st.nodes.first().is_some_and(|n| n.children.is_empty());
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1()
        .child(smartart_action_btn(
            "sa-add-sib",
            IconName::Plus,
            cat.translate("dialogs.smartArt.addSibling"),
            at_cap,
            weak.clone(),
            SmartArtDialogState::add_sibling,
        ))
        .child(smartart_action_btn(
            "sa-add-ch",
            IconName::ListTree,
            cat.translate("dialogs.smartArt.addChild"),
            at_cap || no_sel,
            weak.clone(),
            SmartArtDialogState::add_child,
        ))
        .child(smartart_action_btn(
            "sa-promote",
            IconName::ListIndentDecrease,
            cat.translate("dialogs.smartArt.promote"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::promote,
        ))
        .child(smartart_action_btn(
            "sa-demote",
            IconName::ListIndentIncrease,
            cat.translate("dialogs.smartArt.demote"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::demote,
        ))
        .child(smartart_action_btn(
            "sa-up",
            IconName::ChevronUp,
            cat.translate("dialogs.smartArt.moveUp"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::move_up,
        ))
        .child(smartart_action_btn(
            "sa-down",
            IconName::ChevronDown,
            cat.translate("dialogs.smartArt.moveDown"),
            no_sel,
            weak.clone(),
            SmartArtDialogState::move_down,
        ))
        .child(smartart_action_btn(
            "sa-del",
            IconName::Trash,
            cat.translate("dialogs.smartArt.deleteNode"),
            no_sel || only_one_root,
            weak,
            SmartArtDialogState::delete_selected,
        ))
        .into_any_element()
}

pub(super) fn build_smartart_node_list(
    st: &SmartArtDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut rows = Vec::new();
    smartart_flatten_rows(&st.nodes, 0, &mut rows);
    let mut list = v_flex()
        .w_full()
        .h(px(154.0))
        .overflow_y_scrollbar()
        .gap_1()
        .p_1p5()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background);
    for (idx, row) in rows.into_iter().enumerate() {
        let is_sel = st.selected_node_id.as_deref() == Some(row.id.as_str());
        let w = weak.clone();
        let node_id = row.id;
        let indent_px = (row.depth.min(5) as f32) * 14.0;
        let display_lbl = if row.label.is_empty() {
            " ".to_owned()
        } else {
            row.label
        };
        list = list.child(
            div()
                .id(SharedString::from(format!("sa-node-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().transparent
                })
                .bg(if is_sel {
                    cx.theme().secondary
                } else {
                    cx.theme().transparent
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().w(px(indent_px)))
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(if is_sel {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                }))
                .child(div().text_xs().child(display_lbl))
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.smart_art.select_node(&node_id);
                        view.dialog_host.sync_smartart_label_input(window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    list.into_any_element()
}

pub(super) fn build_smartart_preview_pane(
    st: &SmartArtDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let preview_box = if let Some(img) = st.preview_image.clone() {
        gpui_kit::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image(
                    bounds,
                    bounds,
                    gpui_kit::Corners::default(),
                    std::sync::Arc::clone(&img),
                    0,
                    false,
                );
            },
        )
        .size_full()
        .into_any_element()
    } else {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.smartArt.preview"))
            .into_any_element()
    };
    v_flex()
        .w(px(320.0))
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.smartArt.preview"),
            cx,
        ))
        .child(
            div()
                .w(px(320.0))
                .h(px(210.0))
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(preview_box),
        )
        .into_any_element()
}

pub(in super::super) fn build_smartart_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.smart_art;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_smartart_layout_grid(st.layout, weak.clone(), cat, cx));
    body.push(build_smartart_palette_row(
        st.palette,
        weak.clone(),
        cat,
        cx,
    ));

    let editor_col = v_flex()
        .flex_1()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.smartArt.nodesHeading"),
            cx,
        ))
        .child(build_smartart_tree_toolbar(st, weak.clone(), cat, cx))
        .child(build_smartart_node_list(st, weak.clone(), cx))
        .child(form_row(
            cat.translate("dialogs.smartArt.nodeLabel"),
            input_control(host, "smartart.node_label", 220.0),
            cx,
        ));
    let preview_col = build_smartart_preview_pane(st, cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .items_start()
            .gap_3()
            .w_full()
            .child(editor_col)
            .child(preview_col)
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.smart_art.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.smart_art.validation_error = Some(err);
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

pub(super) fn build_barcode_symbology_tabs(
    selected: BarcodeSymbology,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            BarcodeSymbology::QrCode,
            cat.translate("dialogs.barcode.qrCode"),
        ),
        (
            BarcodeSymbology::Code128,
            cat.translate("dialogs.barcode.code128"),
        ),
        (
            BarcodeSymbology::Ean13,
            cat.translate("dialogs.barcode.ean13"),
        ),
        (
            BarcodeSymbology::Code39,
            cat.translate("dialogs.barcode.code39"),
        ),
    ];
    let dd = render_dropdown_selector(
        "bc-symbology-dd",
        &options,
        selected,
        180.0,
        move |sym, window, app| {
            let _ = weak.update(app, |view, cx| {
                if view.dialog_host.barcode.select_symbology(sym) {
                    view.dialog_host.sync_barcode_inputs(window, cx);
                    view.refresh_barcode_dialog_preview();
                    cx.notify();
                }
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.barcode.symbology"), dd, cx)
}

pub(super) fn build_barcode_ec_row(
    selected: QrErrorCorrection,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (QrErrorCorrection::L, cat.translate("dialogs.barcode.ecLow")),
        (
            QrErrorCorrection::M,
            cat.translate("dialogs.barcode.ecMedium"),
        ),
        (
            QrErrorCorrection::Q,
            cat.translate("dialogs.barcode.ecQuartile"),
        ),
        (
            QrErrorCorrection::H,
            cat.translate("dialogs.barcode.ecHigh"),
        ),
    ];
    let radio = render_radio_selector(
        "bc-ec-radio",
        &options,
        selected,
        true,
        move |level, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.barcode.ec_level = level;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.barcode.errorCorrection"), radio, cx)
}

pub(super) fn build_barcode_swatch_chip(
    chip_id: SharedString,
    hex: &'static str,
    is_bg: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    div()
        .id(chip_id)
        .w(px(18.0))
        .h(px(18.0))
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(gpui_kit::rgb(crate::ui::slot_widgets::parse_rgb_hex_u24(
            hex,
        )))
        .cursor_pointer()
        .on_click(move |_, window, app| {
            w_click_swatch(&weak, hex, is_bg, window, app);
        })
        .into_any_element()
}

pub(super) fn w_click_swatch(
    weak: &WeakEntity<AppWorkspaceView>,
    hex: &'static str,
    is_bg: bool,
    window: &mut Window,
    app: &mut App,
) {
    let _ = weak.update(app, |view, cx| {
        view.dialog_host.syncing_barcode_fields = true;
        if is_bg {
            view.dialog_host.barcode.transparent_bg = false;
            view.dialog_host.barcode.bg_hex_text = hex.to_owned();
            view.dialog_host
                .set_input_text("barcode.bg_hex", hex, window, cx);
        } else {
            view.dialog_host.barcode.fg_hex_text = hex.to_owned();
            view.dialog_host
                .set_input_text("barcode.fg_hex", hex, window, cx);
        }
        view.dialog_host.syncing_barcode_fields = false;
        view.dialog_host.barcode.validation_error = None;
        view.refresh_barcode_dialog_preview();
        cx.notify();
    });
}
