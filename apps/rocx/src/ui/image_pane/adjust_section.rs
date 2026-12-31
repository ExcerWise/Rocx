use super::*;

pub(super) fn find_enclosing_paragraph(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for child in &elem.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(found) = find_enclosing_paragraph(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn resolve_rel_natural_size_pt(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Option<(f64, f64)> {
    let rel = pkg.relationships().find_by_id(Some(part_id), rel_id)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    let target = rel.resolved_target.as_ref()?;
    let bytes = pkg.raw_part(target)?;
    probe_image_natural_size_pt(bytes, None)
}

pub(super) fn parse_crop_fraction(el: &OoxmlElement, attr: &str) -> f64 {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
}

pub(super) fn collect_drawing_attrs(drawing: &OoxmlElement) -> ExtractedDrawingAttrs {
    let mut out = ExtractedDrawingAttrs::default();
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        inspect_drawing_element(el, &mut out);
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    out
}

pub(super) fn inspect_drawing_element(el: &OoxmlElement, out: &mut ExtractedDrawingAttrs) {
    match el.local_name.as_ref() {
        "anchor" => {
            out.is_anchor = true;
            out.behind_doc = matches!(
                el.attr(&XmlNamespace::None, "behindDoc"),
                Some("1" | "true")
            );
        }
        "wrapSquare" => out.wrap_style = Some(ImageWrapStyle::Square),
        "wrapTight" => out.wrap_style = Some(ImageWrapStyle::Tight),
        "wrapThrough" => out.wrap_style = Some(ImageWrapStyle::Through),
        "wrapTopAndBottom" => out.wrap_style = Some(ImageWrapStyle::TopAndBottom),
        "wrapNone" => {
            out.wrap_style = Some(if out.behind_doc {
                ImageWrapStyle::BehindText
            } else {
                ImageWrapStyle::InFrontOfText
            });
        }
        "extent" if out.width_emu.is_none() => {
            out.width_emu = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok());
            out.height_emu = el
                .attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok());
        }
        "xfrm" => {
            if let Some(rot) = el
                .attr(&XmlNamespace::None, "rot")
                .and_then(|s| s.parse::<i32>().ok())
            {
                out.rotation_60k = rot.rem_euclid(FULL_CIRCLE_60K);
            }
            out.flip_h = matches!(el.attr(&XmlNamespace::None, "flipH"), Some("1" | "true"));
            out.flip_v = matches!(el.attr(&XmlNamespace::None, "flipV"), Some("1" | "true"));
        }
        "blip" if el.namespace == XmlNamespace::DrawingMl => {
            if out.raster_rid.is_none() {
                out.raster_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
            }
        }
        "svgBlip" if el.namespace.as_str() == ASVG_NS => {
            if out.svg_rid.is_none() {
                out.svg_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
            }
        }
        "alphaModFix" => {
            if let Some(amt) = el
                .attr(&XmlNamespace::None, "amt")
                .and_then(|s| s.parse::<f64>().ok())
            {
                out.opacity_pct = Some((amt / 1000.0).round().clamp(0.0, 100.0) as i32);
            }
        }
        "srcRect" => {
            out.crop = CropRectFraction {
                left: parse_crop_fraction(el, "l"),
                top: parse_crop_fraction(el, "t"),
                right: parse_crop_fraction(el, "r"),
                bottom: parse_crop_fraction(el, "b"),
            };
        }
        "docPr" if out.alt_text.is_none() => {
            out.alt_text = el.attr(&XmlNamespace::None, "descr").map(ToOwned::to_owned);
        }
        _ => {}
    }
}

pub(super) fn pt_to_emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT)
        .round()
        .clamp(MIN_SIDEBAR_EMU as f64, MAX_SIDEBAR_EMU as f64) as i64
}

pub(super) fn build_cmd(name: &str, params: serde_json::Value) -> CommandRequest {
    CommandRequest::new(
        CommandId::new(name).expect("static valid command id"),
        params,
    )
}

/// Renders the body contents of the contextual Image Settings side pane without outer dock chrome.
#[must_use]
pub(crate) fn render_image_settings_pane_body(props: &ImagePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_3()
        .pl_3()
        .pr(px(
            crate::ui::side_panes::side_pane_scroll_padding_right_px(12.0),
        ))
        .gap_3()
        .child(render_size_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_adjust_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_opacity_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_rotation_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_wrap_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_accessibility_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_replace_and_advanced_section(props, cat, cx))
        .into_any_element()
}

/// Renders the contextual Image Settings side pane (`ActivePanel::ImageSettings`).
#[must_use]
pub fn render_image_settings_pane(props: &ImagePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    let pane = v_flex()
        .id("rocx-image-settings-pane")
        .flex_none()
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
        .h_full()
        .min_h_0();
    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::ImageSettings)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    let body = render_image_settings_pane_body(props, cx);

    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("imageSidebar.title"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

pub(super) fn section_divider(tokens: ChromeUiTokens) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(tokens.ribbon_border)
        .into_any_element()
}

pub(super) fn section_heading_el(title: String, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().foreground)
        .child(title)
        .into_any_element()
}

pub(super) fn render_size_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let has_model = props.model.is_some();
    let has_natural = props.model.is_some_and(|m| m.natural_size_pt.is_some());
    let on_lock = Rc::clone(&props.on_toggle_lock_aspect);
    let on_actual = Rc::clone(&props.on_actual_size);
    let on_fit = Rc::clone(&props.on_fit_to_margin);
    let lock_icon = if props.lock_aspect {
        IconName::Lock
    } else {
        IconName::LockOpen
    };

    let dims_row = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_end()
        .gap_1p5()
        .child(labeled_dim_input(
            cat.translate("dialogs.imageProperties.widthLabel"),
            props.width_input,
            cx,
        ))
        .child(labeled_dim_input(
            cat.translate("dialogs.imageProperties.heightLabel"),
            props.height_input,
            cx,
        ))
        .child(
            Button::new("img-sidebar-lock-aspect")
                .icon(lucide_15_icon(lock_icon))
                .xsmall()
                .ghost()
                .selected(props.lock_aspect)
                .disabled(!has_model)
                .tooltip(cat.translate("dialogs.imageProperties.lockAspectRatio"))
                .on_click(move |_, window, app| on_lock(window, app)),
        );

    let actual_btn = Button::new("img-sidebar-actual-size")
        .label(cat.translate("imageSidebar.actualSize"))
        .outline()
        .small()
        .w_full()
        .disabled(!has_natural)
        .on_click(move |_, window, app| on_actual(window, app));

    let fit_btn = Button::new("img-sidebar-fit-margin")
        .label(cat.translate("imageSidebar.fitToMargin"))
        .outline()
        .small()
        .w_full()
        .disabled(!has_model)
        .on_click(move |_, window, app| on_fit(window, app));

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(cat.translate("imageSidebar.size"), cx))
        .child(dims_row)
        .child(actual_btn)
        .child(fit_btn)
        .child(render_crop_split_button(props, cat, has_model))
        .when(props.crop_mode && has_model, |col| {
            col.child(render_crop_mode_bar(props, cat, cx))
        })
        .into_any_element()
}

pub(super) fn render_crop_mode_bar(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_apply = Rc::clone(&props.on_apply_crop);
    let on_cancel = Rc::clone(&props.on_cancel_crop);
    h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().primary)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(lucide_15_icon(IconName::Crop).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(cat.translate("image.cropMode")),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("img-sidebar-crop-apply")
                        .icon(lucide_15_icon(IconName::Check))
                        .xsmall()
                        .primary()
                        .tooltip(cat.translate("image.cropApply"))
                        .on_click(move |_, window, app| on_apply(window, app)),
                )
                .child(
                    Button::new("img-sidebar-crop-cancel")
                        .icon(lucide_15_icon(IconName::X))
                        .xsmall()
                        .ghost()
                        .tooltip(cat.translate("image.cropCancel"))
                        .on_click(move |_, window, app| on_cancel(window, app)),
                ),
        )
        .into_any_element()
}

pub(super) fn labeled_dim_input(label: String, input: &Entity<InputState>, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(label),
        )
        .child(Input::new(input).xsmall().w_full())
        .into_any_element()
}

pub(super) fn render_crop_split_button(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    enabled: bool,
) -> AnyElement {
    let on_toggle = Rc::clone(&props.on_toggle_crop_mode);
    let on_toggle_menu = Rc::clone(&props.on_toggle_crop_mode);
    let on_open_menu = Rc::clone(&props.on_open_crop_dialog);
    let on_ratio = Rc::clone(&props.on_crop_aspect);
    let on_reset = Rc::clone(&props.on_reset_crop);
    let crop_active = props.crop_mode && enabled;
    let lbl_mode = cat.translate("image.cropMode");
    let lbl_custom = cat.translate("imageSidebar.cropCustom");
    let lbl_1x1 = cat.translate("imageSidebar.cropRatio1x1");
    let lbl_4x3 = cat.translate("imageSidebar.cropRatio4x3");
    let lbl_16x9 = cat.translate("imageSidebar.cropRatio16x9");
    let lbl_reset = cat.translate("imageSidebar.cropReset");

    DropdownButton::new("img-sidebar-crop-split")
        .w_full()
        .outline()
        .small()
        .disabled(!enabled)
        .button(
            Button::new("img-sidebar-crop-main")
                .flex_1()
                .icon(lucide_15_icon(IconName::Crop))
                .label(cat.translate("imageProperties.crop"))
                .selected(crop_active)
                .disabled(!enabled)
                .on_click(move |_, window, app| on_toggle(window, app)),
        )
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            let toggle_cb = Rc::clone(&on_toggle_menu);
            let open_cb = Rc::clone(&on_open_menu);
            let r1 = Rc::clone(&on_ratio);
            let r2 = Rc::clone(&on_ratio);
            let r3 = Rc::clone(&on_ratio);
            let reset_cb = Rc::clone(&on_reset);
            menu.item(
                PopupMenuItem::new(lbl_mode.clone())
                    .checked(crop_active)
                    .on_click(move |_, window, app| toggle_cb(window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_custom.clone())
                    .on_click(move |_, window, app| open_cb(window, app)),
            )
            .separator()
            .item(
                PopupMenuItem::new(lbl_1x1.clone())
                    .on_click(move |_, window, app| r1(1.0, 1.0, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_4x3.clone())
                    .on_click(move |_, window, app| r2(4.0, 3.0, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_16x9.clone())
                    .on_click(move |_, window, app| r3(16.0, 9.0, window, app)),
            )
            .separator()
            .item(
                PopupMenuItem::new(lbl_reset.clone())
                    .on_click(move |_, window, app| reset_cb(window, app)),
            )
        })
        .into_any_element()
}

pub(super) const fn color_mode_label_key(mode: ImageColorMode) -> &'static str {
    match mode {
        ImageColorMode::Normal => "picture.modeNormal",
        ImageColorMode::Grayscale => "picture.modeGrayscale",
        ImageColorMode::BlackWhite => "picture.modeBlackWhite",
        ImageColorMode::Washout => "picture.modeWashout",
        ImageColorMode::Sepia => "picture.modeSepia",
        ImageColorMode::Invert => "picture.modeInvert",
    }
}

pub(super) fn render_effect_slider_row(
    label: String,
    slider: &Entity<SliderState>,
    value_text: String,
    enabled: bool,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .gap_0p5()
        .child(
            h_flex()
                .w_full()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .child(div().text_xs().text_color(muted).child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(value_text),
                ),
        )
        .child(
            div()
                .w_full()
                .child(Slider::new(slider).horizontal().disabled(!enabled)),
        )
        .into_any_element()
}

pub(super) fn render_adjust_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let fx = props.model.map(|m| m.effects).unwrap_or_default();
    let mode_label = cat.translate(color_mode_label_key(fx.color_mode));
    let mode_items: Vec<(ImageColorMode, String, bool)> = COLOR_MODES
        .iter()
        .map(|&m| {
            (
                m,
                cat.translate(color_mode_label_key(m)),
                fx.color_mode == m,
            )
        })
        .collect();
    let on_mode = Rc::clone(&props.on_select_color_mode);
    let on_reset = Rc::clone(&props.on_reset_effects);

    let mode_picker = v_flex()
        .w_full()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("picture.colorMode")),
        )
        .child(
            Button::new("img-sidebar-color-mode")
                .icon(lucide_15_icon(IconName::Palette))
                .label(mode_label)
                .outline()
                .small()
                .w_full()
                .disabled(!enabled)
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (mode, lbl, checked) in &mode_items {
                        let cb = Rc::clone(&on_mode);
                        let m = *mode;
                        menu = menu.item(
                            PopupMenuItem::new(lbl.clone())
                                .checked(*checked)
                                .on_click(move |_, window, app| cb(m, window, app)),
                        );
                    }
                    menu
                }),
        );

    let fmt_signed = |v: i16| {
        if v > 0 {
            format!("+{v}")
        } else {
            v.to_string()
        }
    };

    let reset_btn = Button::new("img-sidebar-reset-effects")
        .icon(lucide_15_icon(IconName::RotateCcw))
        .label(cat.translate("picture.resetEffects"))
        .outline()
        .small()
        .w_full()
        .disabled(!enabled || fx.is_identity())
        .on_click(move |_, window, app| on_reset(window, app));

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(cat.translate("picture.adjust"), cx))
        .child(mode_picker)
        .child(render_effect_slider_row(
            cat.translate("picture.brightness"),
            props.brightness_slider,
            fmt_signed(fx.brightness),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.contrast"),
            props.contrast_slider,
            fmt_signed(fx.contrast),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.saturation"),
            props.saturation_slider,
            fmt_signed(fx.saturation),
            enabled,
            cx,
        ))
        .child(render_effect_slider_row(
            cat.translate("picture.gamma"),
            props.gamma_slider,
            format!("{:.2}", fx.gamma),
            enabled,
            cx,
        ))
        .child(reset_btn)
        .into_any_element()
}

const SIDEBAR_STEPPER_INPUT_HEIGHT_REM: f32 = 1.5;

fn sidebar_stepper_input(input: &Entity<InputState>) -> Input {
    let mut el = Input::new(input).xsmall();
    // `Input::h` only affects multi-line editors; set `style().size.height` so
    // the input matches the paired up/down chevron buttons at every UI scale.
    el.style().size.height = Some(gpui_kit::rems(SIDEBAR_STEPPER_INPUT_HEIGHT_REM).into());
    el
}

pub(super) fn render_opacity_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let on_up = Rc::clone(&props.on_step_opacity);
    let on_down = Rc::clone(&props.on_step_opacity);
    let muted = cx.theme().muted_foreground;

    let steppers = v_flex()
        .flex_none()
        .child(
            Button::new("img-sidebar-opacity-up")
                .icon(lucide_15_icon(IconName::ChevronUp))
                .xsmall()
                .ghost()
                .compact()
                .h(gpui_kit::rems(SIDEBAR_STEPPER_INPUT_HEIGHT_REM * 0.5))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_up(5, window, app)),
        )
        .child(
            Button::new("img-sidebar-opacity-down")
                .icon(lucide_15_icon(IconName::ChevronDown))
                .xsmall()
                .ghost()
                .compact()
                .h(gpui_kit::rems(SIDEBAR_STEPPER_INPUT_HEIGHT_REM * 0.5))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_down(-5, window, app)),
        );

    let row = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(div().text_xs().text_color(muted).child("0"))
        .child(
            div().flex_1().min_w(px(56.0)).child(
                Slider::new(props.opacity_slider)
                    .horizontal()
                    .disabled(!enabled),
            ),
        )
        .child(div().text_xs().text_color(muted).child("100"))
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_0p5()
                .child(
                    div()
                        .w(px(54.0))
                        .child(sidebar_stepper_input(props.opacity_input)),
                )
                .child(steppers),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.opacity"),
            cx,
        ))
        .child(row)
        .into_any_element()
}

pub(super) fn render_rotation_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let flip_h = props.model.is_some_and(|m| m.flip_h);
    let flip_v = props.model.is_some_and(|m| m.flip_v);
    let on_up = Rc::clone(&props.on_step_rotation);
    let on_down = Rc::clone(&props.on_step_rotation);
    let on_ccw = Rc::clone(&props.on_rotate_90);
    let on_cw = Rc::clone(&props.on_rotate_90);
    let on_fh = Rc::clone(&props.on_flip);
    let on_fv = Rc::clone(&props.on_flip);
    let muted = cx.theme().muted_foreground;

    let steppers = v_flex()
        .flex_none()
        .child(
            Button::new("img-sidebar-rot-up")
                .icon(lucide_15_icon(IconName::ChevronUp))
                .xsmall()
                .ghost()
                .compact()
                .h(gpui_kit::rems(SIDEBAR_STEPPER_INPUT_HEIGHT_REM * 0.5))
                .disabled(!enabled)
                .on_click(move |event, window, app| {
                    on_up(1.0, event.modifiers().control, window, app);
                }),
        )
        .child(
            Button::new("img-sidebar-rot-down")
                .icon(lucide_15_icon(IconName::ChevronDown))
                .xsmall()
                .ghost()
                .compact()
                .h(gpui_kit::rems(SIDEBAR_STEPPER_INPUT_HEIGHT_REM * 0.5))
                .disabled(!enabled)
                .on_click(move |event, window, app| {
                    on_down(-1.0, event.modifiers().control, window, app);
                }),
        );

    let angle_row = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(div().text_xs().text_color(muted).child("0°"))
        .child(
            div().flex_1().min_w(px(56.0)).child(
                Slider::new(props.rotation_slider)
                    .horizontal()
                    .disabled(!enabled),
            ),
        )
        .child(div().text_xs().text_color(muted).child("360°"))
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_0p5()
                .child(
                    div()
                        .w(px(58.0))
                        .child(sidebar_stepper_input(props.rotation_input)),
                )
                .child(steppers),
        );

    let rotate_col = v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(cat.translate("imageSidebar.rotate90")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(
                    Button::new("img-sidebar-rot-ccw")
                        .icon(lucide_15_icon(IconName::RotateCcw))
                        .ghost()
                        .small()
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.rotateCounterClockwise"))
                        .on_click(move |_, window, app| on_ccw(false, window, app)),
                )
                .child(
                    Button::new("img-sidebar-rot-cw")
                        .icon(lucide_15_icon(IconName::RotateCw))
                        .ghost()
                        .small()
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.rotateClockwise"))
                        .on_click(move |_, window, app| on_cw(true, window, app)),
                ),
        );

    let flip_col = v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(cat.translate("imageSidebar.flip")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(
                    Button::new("img-sidebar-flip-h")
                        .icon(lucide_15_icon(IconName::FlipHorizontal2))
                        .ghost()
                        .small()
                        .selected(flip_h)
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.flipHorizontal"))
                        .on_click(move |_, window, app| on_fh(true, window, app)),
                )
                .child(
                    Button::new("img-sidebar-flip-v")
                        .icon(lucide_15_icon(IconName::FlipVertical2))
                        .ghost()
                        .small()
                        .selected(flip_v)
                        .disabled(!enabled)
                        .tooltip(cat.translate("imageTransform.flipVertical"))
                        .on_click(move |_, window, app| on_fv(false, window, app)),
                ),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.rotation"),
            cx,
        ))
        .child(angle_row)
        .child(
            h_flex()
                .w_full()
                .flex_row_dir(cx)
                .gap_6()
                .child(rotate_col)
                .child(flip_col),
        )
        .into_any_element()
}

pub(super) fn render_wrap_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_wrap = props.model.map(|m| m.wrap_style);
    let enabled = active_wrap.is_some();
    let on_more = Rc::clone(&props.on_select_wrap);
    let all_items: Vec<(ImageWrapStyle, String, bool)> = ImageWrapStyle::ALL
        .iter()
        .map(|&s| (s, cat.translate(s.label_key()), active_wrap == Some(s)))
        .collect();
    let is_extra_active = active_wrap.is_some_and(|w| !w.is_primary_tile());

    let mut strip = h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .p(px(4.0))
        .rounded_md()
        .border_1()
        .border_color(props.tokens.ribbon_border);

    for tile_style in ImageWrapStyle::PRIMARY_TILES {
        let selected = active_wrap == Some(tile_style);
        let label = cat.translate(tile_style.label_key());
        strip = strip.child(render_wrap_schematic_tile(
            tile_style,
            label,
            selected,
            enabled,
            props.tokens,
            Rc::clone(&props.on_select_wrap),
            cx,
        ));
    }

    strip = strip
        .child(div().w(px(1.0)).h(px(30.0)).bg(props.tokens.ribbon_border))
        .child(
            Button::new("img-sidebar-wrap-more")
                .icon(lucide_15_icon(IconName::ChevronDown))
                .ghost()
                .xsmall()
                .h(px(36.0))
                .selected(is_extra_active)
                .disabled(!enabled)
                .tooltip(cat.translate("imageSidebar.moreWrapStyles"))
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (style, label, checked) in &all_items {
                        let cb = Rc::clone(&on_more);
                        let st = *style;
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(*checked)
                                .on_click(move |_, window, app| cb(st, window, app)),
                        );
                    }
                    menu
                }),
        );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading_el(
            cat.translate("imageSidebar.wrappingStyle"),
            cx,
        ))
        .child(strip)
        .when_some(
            active_wrap.filter(|w| !w.is_primary_tile()),
            |col, extra_style| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate(extra_style.label_key())),
                )
            },
        )
        .into_any_element()
}
