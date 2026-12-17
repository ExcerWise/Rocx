use super::*;

pub(super) fn schematic_line(width_px: f32, color: Hsla) -> AnyElement {
    div()
        .w(px(width_px))
        .h(px(1.5))
        .bg(color)
        .into_any_element()
}

pub(super) fn render_wrap_schematic_tile(
    style: ImageWrapStyle,
    tooltip: String,
    selected: bool,
    enabled: bool,
    tokens: ChromeUiTokens,
    on_select: WrapStyleDispatcher,
    cx: &App,
) -> AnyElement {
    let line_color = cx.theme().muted_foreground;
    let obj_color = cx.theme().primary;
    let border_col = if selected {
        cx.theme().primary
    } else {
        tokens.ribbon_border
    };
    let tile_id = SharedString::from(format!("img-wrap-tile-{}", style.wire_mode()));

    let middle = match style {
        ImageWrapStyle::Inline => h_flex()
            .w_full()
            .items_end()
            .justify_between()
            .child(schematic_line(7.0, line_color))
            .child(div().w(px(14.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(schematic_line(7.0, line_color))
            .into_any_element(),
        ImageWrapStyle::Square => h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color)),
            )
            .child(div().w(px(14.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(8.0, line_color)),
            )
            .into_any_element(),
        _ => h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .gap(px(3.0))
                    .child(schematic_line(11.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(11.0, line_color)),
            )
            .child(div().w(px(12.0)).h(px(14.0)).rounded_xs().bg(obj_color))
            .child(
                v_flex()
                    .items_end()
                    .gap(px(3.0))
                    .child(schematic_line(11.0, line_color))
                    .child(schematic_line(8.0, line_color))
                    .child(schematic_line(11.0, line_color)),
            )
            .into_any_element(),
    };

    let glyph = v_flex()
        .w(px(36.0))
        .h(px(28.0))
        .justify_between()
        .items_center()
        .child(schematic_line(34.0, line_color))
        .child(middle)
        .child(schematic_line(34.0, line_color));

    Button::new(tile_id)
        .ghost()
        .flex_1()
        .h(px(40.0))
        .p_0()
        .rounded_sm()
        .border_1()
        .border_color(border_col)
        .when(selected, |b| b.border_2().bg(tokens.active_chip_bg))
        .disabled(!enabled)
        .tooltip(tooltip)
        .on_click(move |_, window, app| on_select(style, window, app))
        .child(glyph)
        .into_any_element()
}

pub(super) fn render_accessibility_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let is_decorative = props.model.is_some_and(|m| m.decorative);
    let on_toggle = Rc::clone(&props.on_toggle_decorative);

    v_flex()
        .w_full()
        .gap_2()
        .child(section_heading_el(
            cat.translate("imageSidebar.accessibility"),
            cx,
        ))
        .child(
            Checkbox::new("img-sidebar-decorative")
                .label(cat.translate("dialogs.imageProperties.markAsDecorative"))
                .checked(is_decorative)
                .disabled(!enabled)
                .on_click(move |checked, window, app| on_toggle(*checked, window, app)),
        )
        .child(
            v_flex()
                .w_full()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.imageProperties.altText")),
                )
                .child(
                    Input::new(props.alt_text_input)
                        .xsmall()
                        .w_full()
                        .disabled(!enabled || is_decorative),
                ),
        )
        .into_any_element()
}

pub(super) fn render_replace_and_advanced_section(
    props: &ImagePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let enabled = props.model.is_some();
    let on_replace_default = Rc::clone(&props.on_replace_image);
    let on_replace_menu = Rc::clone(&props.on_replace_image);
    let on_advanced = Rc::clone(&props.on_show_advanced);
    let lbl_from_file = cat.translate("imageSidebar.replaceFromFile");
    let lbl_keep_size = cat.translate("imageSidebar.replaceKeepSize");

    let replace_btn = DropdownButton::new("img-sidebar-replace-split")
        .w_full()
        .outline()
        .small()
        .disabled(!enabled)
        .button(
            Button::new("img-sidebar-replace-main")
                .flex_1()
                .label(cat.translate("imageSidebar.replaceImage"))
                .disabled(!enabled)
                .on_click(move |_, window, app| on_replace_default(false, window, app)),
        )
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            let cb1 = Rc::clone(&on_replace_menu);
            let cb2 = Rc::clone(&on_replace_menu);
            menu.item(
                PopupMenuItem::new(lbl_from_file.clone())
                    .on_click(move |_, window, app| cb1(false, window, app)),
            )
            .item(
                PopupMenuItem::new(lbl_keep_size.clone())
                    .on_click(move |_, window, app| cb2(true, window, app)),
            )
        });

    let advanced_link = h_flex().w_full().justify_center().pt_1().child(
        div()
            .id("img-sidebar-show-advanced")
            .text_sm()
            .text_color(cx.theme().foreground)
            .underline()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click(move |_, window, app| on_advanced(window, app))
            })
            .child(cat.translate("imageSidebar.showAdvanced")),
    );

    v_flex()
        .w_full()
        .gap_2()
        .child(replace_btn)
        .child(advanced_link)
        .into_any_element()
}
