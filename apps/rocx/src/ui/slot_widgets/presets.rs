use super::*;

/// Margin preset descriptors mapping engine names to localized UI labels.
#[must_use]
pub fn margin_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("normal", cat.translate("styles.normal")),
        ("narrow", cat.translate("layout.marginNarrow")),
        ("moderate", cat.translate("layout.marginModerate")),
        ("wide", cat.translate("layout.marginWide")),
    ]
}

/// Orientation preset descriptors mapping engine names to localized labels.
#[must_use]
pub fn orientation_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("portrait", cat.translate("dialogs.pageSetup.portrait")),
        ("landscape", cat.translate("dialogs.pageSetup.landscape")),
    ]
}

/// Page size preset descriptors mapping engine names to localized labels.
#[must_use]
pub fn page_size_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        (
            "letter",
            cat.translate("dialogs.pageSetup.pageSizes.letter"),
        ),
        ("a4", cat.translate("dialogs.pageSetup.pageSizes.a4")),
        ("legal", cat.translate("dialogs.pageSetup.pageSizes.legal")),
        ("a5", cat.translate("dialogs.pageSetup.pageSizes.a5")),
        ("a3", cat.translate("dialogs.pageSetup.pageSizes.a3")),
    ]
}

/// Column count presets accepted by `layout.columns`.
#[must_use]
pub fn column_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("one", cat.translate("layout.columnsOne")),
        ("two", cat.translate("layout.columnsTwo")),
        ("three", cat.translate("layout.columnsThree")),
    ]
}

/// Line numbering presets accepted by `layout.lineNumbers`.
#[must_use]
pub fn line_numbers_presets(cat: &Catalog) -> [(&'static str, String); 4] {
    [
        ("none", cat.translate("dialogs.lineNumbers.none")),
        (
            "continuous",
            cat.translate("dialogs.lineNumbers.continuous"),
        ),
        (
            "restartPage",
            cat.translate("dialogs.lineNumbers.restartEachPage"),
        ),
        (
            "restartSection",
            cat.translate("dialogs.lineNumbers.restartEachSection"),
        ),
    ]
}

/// Drawing wrap mode presets accepted by `image.wrap` (`parse_drawing_wrap`).
#[must_use]
pub fn image_wrap_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("inline", cat.translate("imageWrap.inline")),
        ("square", cat.translate("imageWrap.square")),
        ("tight", cat.translate("imageWrap.tight")),
        ("through", cat.translate("imageWrap.through")),
        ("topAndBottom", cat.translate("imageWrap.topAndBottom")),
        ("none", cat.translate("imageWrap.inFrontOfText")),
        ("behindText", cat.translate("imageWrap.behindText")),
    ]
}

/// Drawing color adjustment mode presets accepted by `image.colorMode` (`image.effects`).
#[must_use]
pub fn image_color_mode_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("normal", cat.translate("picture.modeNormal")),
        ("grayscale", cat.translate("picture.modeGrayscale")),
        ("blackWhite", cat.translate("picture.modeBlackWhite")),
        ("washout", cat.translate("picture.modeWashout")),
        ("sepia", cat.translate("picture.modeSepia")),
        ("invert", cat.translate("picture.modeInvert")),
    ]
}

/// Shape outline dash pattern presets accepted by `shape.outlineDash` (`shape.style`).
#[must_use]
pub fn shape_dash_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("solid", cat.translate("shape.pane.dashes.solid")),
        ("dash", cat.translate("shape.pane.dashes.dash")),
        ("dot", cat.translate("shape.pane.dashes.dot")),
        ("dashDot", cat.translate("shape.pane.dashes.dashDot")),
    ]
}

/// Vertical cell alignment presets for `table.cellAlign`.
#[must_use]
pub fn table_align_presets(cat: &Catalog) -> Vec<(&'static str, String)> {
    vec![
        ("top", cat.translate("tableAdvanced.top")),
        ("center", cat.translate("tableAdvanced.middle")),
        ("bottom", cat.translate("tableAdvanced.bottom")),
    ]
}

/// Markup display mode presets mapping engine wire names and [`MarkupViewMode`] to localized labels.
#[must_use]
pub fn markup_mode_presets(cat: &Catalog) -> Vec<(&'static str, MarkupViewMode, String)> {
    vec![
        (
            "allMarkup",
            MarkupViewMode::AllMarkup,
            cat.translate("review.allMarkup"),
        ),
        (
            "simpleMarkup",
            MarkupViewMode::SimpleMarkup,
            cat.translate("review.simpleMarkup"),
        ),
        (
            "noMarkup",
            MarkupViewMode::NoMarkup,
            cat.translate("review.noMarkup"),
        ),
        (
            "original",
            MarkupViewMode::Original,
            cat.translate("review.original"),
        ),
    ]
}

/// Produces the exact `review.setMarkupFilter` JSON payload toggling one markup category flag.
#[must_use]
pub fn toggle_markup_category_payload(current: &MarkupFilter, field: &'static str) -> Value {
    match field {
        "showComments" | "show_comments" => {
            json!({ "showComments": !current.show_comments })
        }
        "showInsertionsDeletions" | "show_insertions_deletions" => {
            json!({ "showInsertionsDeletions": !current.show_insertions_deletions })
        }
        "showFormatting" | "show_formatting" => {
            json!({ "showFormatting": !current.show_formatting })
        }
        _ => json!({}),
    }
}

/// Produces the exact `review.setMarkupFilter` JSON payload toggling one reviewer in `hiddenAuthors`.
#[must_use]
pub fn toggle_reviewer_filter_payload(current: &MarkupFilter, reviewer: &str) -> Value {
    let mut hidden = current.hidden_authors.clone();
    if !hidden.remove(reviewer) {
        hidden.insert(reviewer.to_owned());
    }
    json!({ "hiddenAuthors": hidden })
}

/// Produces the exact `review.setMarkupFilter` JSON payload clearing all hidden reviewers.
#[must_use]
pub fn clear_reviewer_filter_payload() -> Value {
    json!({ "hiddenAuthors": [] })
}

/// Paragraph border presets producing exact `paragraph.borders` JSON payloads.
#[must_use]
pub fn paragraph_border_presets(cat: &Catalog) -> Vec<(String, Value)> {
    let single_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "single",
            "sizeEighthsPt": 4,
            "spacePt": 1,
            "color": "auto"
        })
    };
    vec![
        (
            cat.translate("table.borders.bottom"),
            json!({ "edges": [single_edge("bottom")] }),
        ),
        (
            cat.translate("table.borders.top"),
            json!({ "edges": [single_edge("top")] }),
        ),
        (
            cat.translate("table.borders.outside"),
            json!({
                "edges": [
                    single_edge("top"),
                    single_edge("bottom"),
                    single_edge("left"),
                    single_edge("right"),
                ]
            }),
        ),
        (cat.translate("table.borders.none"), json!({ "edges": [] })),
    ]
}

/// Table cell border presets producing exact `table.cellBorders` JSON payloads.
#[must_use]
pub fn table_border_presets(cat: &Catalog) -> Vec<(String, Value)> {
    let single_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "single",
            "sizeEighthsPt": 4,
            "color": "auto"
        })
    };
    let none_edge = |edge: &str| {
        json!({
            "edge": edge,
            "val": "none",
            "sizeEighthsPt": 0,
            "color": "auto"
        })
    };
    vec![
        (
            cat.translate("table.borders.all"),
            json!({
                "borders": [
                    single_edge("top"),
                    single_edge("bottom"),
                    single_edge("left"),
                    single_edge("right"),
                    single_edge("insideH"),
                    single_edge("insideV"),
                ]
            }),
        ),
        (
            cat.translate("table.borders.none"),
            json!({
                "borders": [
                    none_edge("top"),
                    none_edge("bottom"),
                    none_edge("left"),
                    none_edge("right"),
                    none_edge("insideH"),
                    none_edge("insideV"),
                ]
            }),
        ),
    ]
}

pub(super) fn should_show_button_label(slot_id: &str, compact: bool) -> bool {
    if compact {
        return false;
    }
    !matches!(
        slot_id,
        "edit.undo"
            | "edit.redo"
            | "edit.cut"
            | "edit.copy"
            | "edit.paste"
            | "edit.pasteSpecial"
            | "edit.formatPainter"
            | "text.bold"
            | "text.italic"
            | "text.underline"
            | "text.strike"
            | "text.subscript"
            | "text.superscript"
            | "text.clearFormatting"
            | "format.font"
            | "format.paragraph"
            | "format.tabs"
            | "format.bordersAndShading"
            | "paragraph.listBullet"
            | "paragraph.listOrdered"
            | "paragraph.decreaseIndent"
            | "paragraph.increaseIndent"
            | "paragraph.alignLeft"
            | "paragraph.alignCenter"
            | "paragraph.alignRight"
            | "paragraph.alignJustify"
            | "comment.prev"
            | "comment.next"
            | "review.prev_change"
            | "review.next_change"
            | "headerFooter.prevSection"
            | "headerFooter.nextSection"
            | "view.zoom_in"
            | "view.zoom_out"
    )
}

pub(super) fn style_ribbon_dropdown_button(btn: Button, compact: bool) -> Button {
    if compact {
        btn.large().text_sm().outline()
    } else {
        btn.small()
            .text_xs()
            .h(px(RIBBON_ICON_BUTTON_PX))
            .px_1p5()
            .outline()
    }
}

/// Renders any [`ProjectedSlot`] uniformly for Ribbon groups or Classic toolbars (`R5`).
#[must_use]
pub fn render_projected_slot(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> AnyElement {
    let cat = catalog(ctx.locale);
    let el = match slot.descriptor.shape {
        SlotShape::Dropdown => render_slot_dropdown(slot, ctx, cat, cx),
        SlotShape::ColorSplit => render_slot_color_split(slot, ctx, cat),
        SlotShape::Stepper if slot.descriptor.id == "view.zoom" => render_zoom_dropdown(slot, ctx),
        SlotShape::Stepper if slot.descriptor.id == "view.gridConfig" => {
            render_grid_config_dropdown(slot, ctx, cat)
        }
        SlotShape::Stepper
            if matches!(
                slot.descriptor.id,
                "headerFooter.headerDistance" | "headerFooter.footerDistance"
            ) =>
        {
            render_hf_distance_stepper(slot, ctx, cx)
        }
        SlotShape::Icon | SlotShape::Stepper => render_slot_icon_button(slot, ctx),
    };
    wrap_help_target(
        el,
        ctx.help_registry,
        HelpTarget::Slot(slot.descriptor.id),
        HELP_PRIORITY_CONTROL,
        slot.label.clone(),
    )
}

pub(super) fn render_hf_distance_stepper(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let current_twips = if slot_id == "headerFooter.headerDistance" {
        ctx.hf_header_distance_twips
    } else {
        ctx.hf_footer_distance_twips
    }
    .clamp(0, 31_680);
    let step_twips = 72; // 0.05 in
    let dec_twips = (current_twips - step_twips).max(0);
    let inc_twips = (current_twips + step_twips).min(31_680);
    let value_label = format!("{:.2}\"", f64::from(current_twips) / 1440.0);
    let enabled = slot.state.enabled;
    let on_inc = Rc::clone(&ctx.on_slot);
    let on_dec = Rc::clone(&ctx.on_slot);

    let steppers = v_flex()
        .flex_none()
        .child(
            Button::new(SharedString::from(format!(
                "{}-inc-{slot_id}",
                ctx.id_prefix
            )))
            .icon(lucide_15_icon(IconName::ChevronUp))
            .xsmall()
            .ghost()
            .compact()
            .h(px(12.0))
            .disabled(!enabled || current_twips >= 31_680)
            .on_click(move |_, window, app| {
                on_inc(slot_id, Some(json!(inc_twips)), window, app);
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "{}-dec-{slot_id}",
                ctx.id_prefix
            )))
            .icon(lucide_15_icon(IconName::ChevronDown))
            .xsmall()
            .ghost()
            .compact()
            .h(px(12.0))
            .disabled(!enabled || current_twips <= 0)
            .on_click(move |_, window, app| {
                on_dec(slot_id, Some(json!(dec_twips)), window, app);
            }),
        );

    h_flex()
        .id(SharedString::from(format!(
            "{}-step-{slot_id}",
            ctx.id_prefix
        )))
        .flex_none()
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(slot.label.clone()),
        )
        .child(
            div()
                .min_w(px(38.0))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(value_label),
        )
        .child(steppers)
        .into_any_element()
}

pub(super) fn render_zoom_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
) -> AnyElement {
    let options = zoom_presets()
        .iter()
        .map(|(factor, lbl)| {
            let checked = ((factor - ctx.current_zoom).abs() * 100.0) < 0.5;
            ((*lbl).to_owned(), json!(*factor), checked)
        })
        .collect();
    let zoom_pct = (ctx.current_zoom * 100.0).clamp(20.0, 600.0);
    let el = render_simple_option_dropdown(slot, ctx, format!("{zoom_pct:.0}%"), options);
    let dispatch = Rc::clone(&ctx.on_slot);
    let cur = ctx.current_zoom;
    let slot_id = slot.descriptor.id;
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let presets: Vec<f64> = zoom_presets().iter().map(|(f, _)| *f).collect();
        let next = step_preset_f64(&presets, cur, step);
        dispatch(slot_id, Some(json!(next)), window, app);
    })
}

pub(super) fn render_grid_config_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let grid = ctx.grid_config.sanitized();
    let label = if ctx.compact {
        format!("{:.0} pt", grid.grid_spacing_pt)
    } else {
        format!("{}: {:.0} pt", slot.label, grid.grid_spacing_pt)
    };
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let grid_prefix = cat.translate("view.gridConfig");
    let base_prefix = cat.translate("view.baselineGrid");
    let _ = &grid_prefix;
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let el = btn
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for &pt in GRID_SPACING_PRESETS_PT {
                let d = Rc::clone(&menu_dispatch);
                let checked = (grid.grid_spacing_pt - pt).abs() < 0.05;
                menu = menu.item(
                    PopupMenuItem::new(format!("{grid_prefix} — {pt:.0} pt"))
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            d(slot_id, Some(json!({ "gridSpacingPt": pt })), window, cx);
                        }),
                );
            }
            menu = menu.separator();
            for &pt in BASELINE_STEP_PRESETS_PT {
                let d = Rc::clone(&menu_dispatch);
                let checked = (grid.baseline_step_pt - pt).abs() < 0.05;
                menu = menu.item(
                    PopupMenuItem::new(format!("{base_prefix} — {pt:.0} pt"))
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            d(slot_id, Some(json!({ "baselineStepPt": pt })), window, cx);
                        }),
                );
            }
            menu
        })
        .into_any_element();
    let scroll_dispatch = Rc::clone(&ctx.on_slot);
    let cur_spacing = grid.grid_spacing_pt;
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let next = step_preset_f32(GRID_SPACING_PRESETS_PT, cur_spacing, step);
        scroll_dispatch(slot_id, Some(json!({ "gridSpacingPt": next })), window, app);
    })
}

/// Computes click parameters for slot buttons, enabling double-click sticky lock on Format Painter.
#[must_use]
pub fn slot_click_params_for_event(
    slot_id: &str,
    event: &ClickEvent,
    default_val: Option<Value>,
) -> Option<Value> {
    let double_clicked = match event {
        ClickEvent::Mouse(m) => m.down.click_count >= 2 || m.up.click_count >= 2,
        ClickEvent::Touch(t) => t.tap_count >= 2,
        ClickEvent::Keyboard(_) => false,
    };
    if slot_id == "edit.formatPainter" && double_clicked {
        return Some(json!({ "sticky": true }));
    }
    default_val
}

/// Renders a standard action/toggle/dialog button driven by [`ProjectedSlot`].
#[must_use]
pub fn render_slot_icon_button(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let dispatch = Rc::clone(&ctx.on_slot);
    let default_val = default_param_for_slot(slot_id);
    let show_label = should_show_button_label(slot_id, ctx.compact);
    let elem_id = format!("{}-slot-{slot_id}", ctx.id_prefix);
    let is_active = slot.state.active || (slot_id == "image.crop" && ctx.image_crop_mode);

    let mut btn = Button::new(SharedString::from(elem_id))
        .icon(lucide_15_icon(slot_icon(slot_id)))
        .selected(is_active)
        .disabled(!slot.state.enabled)
        .tooltip(tip)
        .when(ctx.compact, |b| b.large().when(show_label, |b| b.text_sm()))
        .when(!ctx.compact, |b| {
            b.with_size(Size::Size(px(RIBBON_ICON_BUTTON_PX)))
                .when(show_label, |b| {
                    b.h(px(RIBBON_ICON_BUTTON_PX)).px_1p5().text_xs()
                })
        })
        .when(is_active, |b| b.primary())
        .when(!is_active, |b| b.ghost())
        .on_click(move |event, window, cx| {
            let param = slot_click_params_for_event(slot_id, event, default_val.clone());
            dispatch(slot_id, param, window, cx);
        });

    if show_label {
        btn = btn.label(slot.label.clone());
    }
    btn.into_any_element()
}

/// Renders the contextual `Apply` / `Cancel` / `Crop…` pill shown when direct image crop mode is active.
#[must_use]
pub(crate) fn render_crop_mode_pill(
    id_prefix: &'static str,
    locale: Locale,
    on_slot: &SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let on_apply = Rc::clone(on_slot);
    let on_cancel = Rc::clone(on_slot);
    let on_dialog = Rc::clone(on_slot);
    let apply_id = SharedString::from(format!("{id_prefix}-crop-apply"));
    let cancel_id = SharedString::from(format!("{id_prefix}-crop-cancel"));
    let dialog_id = SharedString::from(format!("{id_prefix}-crop-dialog"));
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().primary)
        .bg(cx.theme().secondary)
        .child(
            Button::new(apply_id)
                .icon(lucide_15_icon(IconName::Check))
                .label(cat.translate("image.cropApply"))
                .xsmall()
                .primary()
                .on_click(move |_, window, cx| on_apply("image.cropApply", None, window, cx)),
        )
        .child(
            Button::new(cancel_id)
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("image.cropCancel"))
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| on_cancel("image.cropCancel", None, window, cx)),
        )
        .child(
            Button::new(dialog_id)
                .icon(lucide_15_icon(IconName::Crop))
                .label(cat.translate("imageSidebar.cropCustom"))
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    on_dialog("image.crop", Some(json!({ "dialog": true })), window, cx);
                }),
        )
        .into_any_element()
}

/// Returns `true` when a dropdown or color-split slot may attach an interactive popup menu.
#[must_use]
pub(crate) const fn should_attach_slot_dropdown_menu(slot: &ProjectedSlot) -> bool {
    slot.state.enabled
}

/// Returns `true` only when a dropdown has enough entries to need vertical scrolling.
#[must_use]
pub(crate) const fn should_dropdown_scroll(item_count: usize, max_unscrolled: usize) -> bool {
    item_count > max_unscrolled
}
