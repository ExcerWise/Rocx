use super::*;

// --- Shared Widget Helpers (RTL-aware, shallow complexity) ---

/// Canonical height (in `rem`) shared by single-line dialog edit fields and every
/// button, dropdown trigger, or color selector placed beside an edit field.
pub(crate) const DIALOG_INPUT_HEIGHT_REM: f32 = 1.9;

/// Returns the canonical [`gpui_kit::Rems`] height for single-line dialog edit fields
/// and adjacent buttons.
#[must_use]
pub(crate) const fn dialog_input_height() -> gpui_kit::Rems {
    gpui_kit::rems(DIALOG_INPUT_HEIGHT_REM)
}

/// Creates a [`Button`] sized to match the height of an adjacent single-line dialog
/// edit field ([`dialog_input_height`]) without shrinking in horizontal flex rows.
#[must_use]
pub(crate) fn input_adjacent_button(id: impl Into<gpui_kit::ElementId>) -> Button {
    Button::new(id)
        .small()
        .h(dialog_input_height())
        .flex_shrink_0()
}

pub(in super::super) const fn dialog_single_line_input_padding_x_px(small: bool) -> f32 {
    if small { 4.0 } else { 5.0 }
}

pub(in super::super) const fn dialog_single_line_input_metrics(small: bool) -> (f32, f32, f32) {
    if small {
        (DIALOG_INPUT_HEIGHT_REM, 1.0, 1.35)
    } else {
        (DIALOG_INPUT_HEIGHT_REM, 2.0, 1.4)
    }
}

pub(crate) fn configure_dialog_single_line_input(mut input: Input, small: bool) -> Input {
    let pad_x_px = dialog_single_line_input_padding_x_px(small);
    let (height_rem, pad_y_px, line_height_mult) = dialog_single_line_input_metrics(small);
    // `Input::h` only affects multi-line editors; setting `style().size.height` applies
    // after `input_h`/`input_py` via `refine_style` so descenders never clip.
    input.style().size.height = Some(gpui_kit::rems(height_rem).into());
    input
        .px(px(pad_x_px))
        .py(px(pad_y_px))
        .line_height(gpui_kit::relative(line_height_mult))
}

pub(in super::super) fn input_control(
    host: &DialogHost,
    key: &'static str,
    width_px: f32,
) -> AnyElement {
    input_control_disabled(host, key, width_px, false)
}

pub(in super::super) fn input_control_disabled(
    host: &DialogHost,
    key: &'static str,
    width_px: f32,
    disabled: bool,
) -> AnyElement {
    let Some(entity) = host.inputs.get(key) else {
        return div()
            .w(px(width_px))
            .max_w_full()
            .h(dialog_input_height())
            .into_any_element();
    };
    configure_dialog_single_line_input(
        Input::new(entity)
            .w(px(width_px))
            .max_w_full()
            .disabled(disabled),
        false,
    )
    .into_any_element()
}

pub(in super::super) fn input_control_full_width(
    host: &DialogHost,
    key: &'static str,
) -> AnyElement {
    input_control_full_width_disabled(host, key, false)
}

pub(in super::super) fn input_control_full_width_disabled(
    host: &DialogHost,
    key: &'static str,
    disabled: bool,
) -> AnyElement {
    let Some(entity) = host.inputs.get(key) else {
        return div().w_full().h(dialog_input_height()).into_any_element();
    };
    configure_dialog_single_line_input(Input::new(entity).w_full().disabled(disabled), false)
        .into_any_element()
}

pub(in super::super) fn section_heading(title: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .pt_1p5()
        .pb_0p5()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
        .into_any_element()
}

pub(in super::super) fn form_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_3()
        .py_0p5()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .min_w(px(116.0))
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

pub(in super::super) fn form_grid_pair(
    left: AnyElement,
    right: AnyElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .gap_4()
        .w_full()
        .min_w_0()
        .child(div().flex_1().min_w_0().child(left))
        .child(div().flex_1().min_w_0().child(right))
        .into_any_element()
}

pub(in super::super) fn error_banner(msg: Option<&str>, cx: &App) -> Option<AnyElement> {
    let text = msg?;
    Some(
        div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().danger)
            .bg(cx.theme().danger.opacity(0.12))
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(text.to_owned())
            .into_any_element(),
    )
}

pub(in super::super) fn info_banner(msg: Option<&str>, cx: &App) -> Option<AnyElement> {
    let text = msg?;
    Some(
        div()
            .w_full()
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(text.to_owned())
            .into_any_element(),
    )
}

pub(in super::super) fn option_pill(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    _cx: &App,
) -> Button {
    let btn = Button::new(id)
        .small()
        .border_1()
        .h(dialog_input_height())
        .line_height(gpui_kit::relative(1.45))
        .px_3()
        .label(label.into());
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

pub(in super::super) fn option_pill_with_mnemonic(
    id: impl Into<gpui_kit::ElementId>,
    target: Option<char>,
    label: &str,
    selected: bool,
    cx: &App,
) -> Button {
    let btn = mnemonics::button_with_mnemonic(
        id,
        target,
        label,
        mnemonics::current_dialog_show_mnemonics(),
        cx,
    )
    .small()
    .border_1()
    .h(dialog_input_height())
    .line_height(gpui_kit::relative(1.45))
    .px_3();
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

pub(in super::super) fn option_pill_with_icon(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    option_pill(id, label, selected, cx).icon(lucide_15_icon(icon))
}

pub(in super::super) fn option_pill_with_icon_and_mnemonic(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    target: Option<char>,
    label: &str,
    selected: bool,
    cx: &App,
) -> Button {
    option_pill_with_mnemonic(id, target, label, selected, cx).icon(lucide_15_icon(icon))
}

#[must_use]
pub(crate) const fn dropdown_scroll_max_height(option_count: usize) -> Option<f32> {
    if option_count > DROPDOWN_SCROLL_THRESHOLD {
        Some(DROPDOWN_MAX_HEIGHT_PX)
    } else {
        None
    }
}

#[must_use]
pub(crate) const fn dropdown_item_right_padding(option_count: usize) -> f32 {
    if dropdown_scroll_max_height(option_count).is_some() {
        DROPDOWN_SCROLLBAR_GUTTER_PX
    } else {
        0.0
    }
}

#[must_use]
pub(in super::super) fn resolve_disabled_flags(
    option_count: usize,
    disabled: &[bool],
) -> Vec<bool> {
    (0..option_count)
        .map(|idx| disabled.get(idx).copied().unwrap_or(false))
        .collect()
}

#[must_use]
pub(in super::super) fn selected_option_label<T: PartialEq>(
    options: &[(T, String)],
    selected: &T,
) -> String {
    options
        .iter()
        .find(|(val, _)| val == selected)
        .or_else(|| options.first())
        .map_or_else(String::new, |(_, label)| label.clone())
}

#[must_use]
pub(in super::super) fn selected_option_label_by_index(
    labels: &[String],
    selected_index: Option<usize>,
) -> String {
    selected_index
        .and_then(|idx| labels.get(idx))
        .or_else(|| labels.first())
        .cloned()
        .unwrap_or_default()
}

#[must_use]
pub(in super::super) const fn radio_horizontal_for_narrow_pane(option_count: usize) -> bool {
    option_count <= 2
}

pub(super) fn build_radio_group<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    radios: impl IntoIterator<Item = Radio>,
    values: Vec<T>,
    selected_index: Option<usize>,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let group = if horizontal {
        RadioGroup::horizontal(id).w_full().min_w_0().flex_wrap()
    } else {
        RadioGroup::vertical(id).w_full().min_w_0()
    };
    group
        .selected_index(selected_index)
        .children(radios)
        .on_change(move |idx, window, app| {
            if let Some(&val) = values.get(*idx) {
                on_select(val, window, app);
            }
        })
        .into_any_element()
}

pub(in super::super) fn render_radio_selector<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    render_radio_selector_with_disabled(id, options, selected, horizontal, &[], on_select, cx)
}

pub(in super::super) fn render_radio_selector_with_disabled<
    T: PartialEq + Copy + Send + Sync + 'static,
>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    horizontal: bool,
    disabled: &[bool],
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let selected_index = options.iter().position(|(val, _)| *val == selected);
    let disabled_flags = resolve_disabled_flags(options.len(), disabled);
    let values: Vec<T> = options.iter().map(|(val, _)| *val).collect();
    let radios =
        options
            .iter()
            .zip(disabled_flags)
            .enumerate()
            .map(|(idx, ((_, label), is_disabled))| {
                Radio::new(idx).label(label.clone()).disabled(is_disabled)
            });
    build_radio_group(id, radios, values, selected_index, horizontal, on_select)
}

pub(in super::super) fn render_radio_selector_with_icons<
    T: PartialEq + Copy + Send + Sync + 'static,
>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, IconName, String)],
    selected: T,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let selected_index = options.iter().position(|(val, _, _)| *val == selected);
    let values: Vec<T> = options.iter().map(|(val, _, _)| *val).collect();
    let radios = options.iter().enumerate().map(|(idx, (_, icon, label))| {
        Radio::new(idx).accessibility_label(label.clone()).child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .line_height(gpui_kit::relative(1.4))
                .child(lucide_15_icon(*icon))
                .child(label.clone()),
        )
    });
    build_radio_group(id, radios, values, selected_index, horizontal, on_select)
}

pub(crate) fn dropdown_presets_with_custom<T: PartialEq>(
    presets: &[(T, String)],
    current: &T,
    custom_label: &str,
) -> (Vec<String>, usize) {
    let mut labels: Vec<String> = presets.iter().map(|(_, label)| label.clone()).collect();
    if let Some(idx) = presets.iter().position(|(val, _)| val == current) {
        (labels, idx)
    } else {
        labels.push(custom_label.to_owned());
        let custom_idx = labels.len() - 1;
        (labels, custom_idx)
    }
}

pub(in super::super) fn render_dropdown_selector<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    min_width_px: f32,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    render_dropdown_selector_disabled(id, options, selected, false, min_width_px, on_select, cx)
}

pub(in super::super) fn render_dropdown_selector_disabled<
    T: PartialEq + Copy + Send + Sync + 'static,
>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    disabled: bool,
    min_width_px: f32,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let current_label = selected_option_label(options, &selected);
    let selected_index = options.iter().position(|(val, _)| *val == selected);
    let labels: Vec<String> = options.iter().map(|(_, label)| label.clone()).collect();
    let values: Vec<T> = options.iter().map(|(val, _)| *val).collect();
    render_dropdown_menu_with_label(
        id,
        current_label,
        &labels,
        selected_index,
        disabled,
        min_width_px,
        move |idx, window, app| {
            if let Some(&val) = values.get(idx) {
                on_select(val, window, app);
            }
        },
        cx,
    )
}

pub(in super::super) fn render_dropdown_index_selector(
    id: impl Into<gpui_kit::ElementId>,
    labels: &[String],
    selected_index: Option<usize>,
    min_width_px: f32,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let current_label = selected_option_label_by_index(labels, selected_index);
    render_dropdown_menu_with_label(
        id,
        current_label,
        labels,
        selected_index,
        false,
        min_width_px,
        on_select,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn render_dropdown_menu_with_label(
    id: impl Into<gpui_kit::ElementId>,
    current_label: String,
    labels: &[String],
    selected_index: Option<usize>,
    disabled: bool,
    min_width_px: f32,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let menu_labels = labels.to_vec();
    let on_select = Rc::new(on_select);
    Button::new(id)
        .small()
        .outline()
        .min_w(px(min_width_px))
        .max_w_full()
        .h(dialog_input_height())
        .disabled(disabled || menu_labels.is_empty())
        .accessibility_label(current_label.clone())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.45))
                        .child(current_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            let max_h = dropdown_scroll_max_height(menu_labels.len());
            let right_pad = dropdown_item_right_padding(menu_labels.len());
            if let Some(cap) = max_h {
                menu = menu.scrollable(true).max_h(px(cap));
            }
            for (idx, label) in menu_labels.iter().enumerate() {
                let is_sel = selected_index == Some(idx);
                let cb = Rc::clone(&on_select);
                let item = if right_pad > 0.0 {
                    let text = label.clone();
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(right_pad))
                            .line_height(gpui_kit::relative(1.35))
                            .child(text.clone())
                    })
                } else {
                    PopupMenuItem::new(label.clone())
                };
                menu = menu.item(item.checked(is_sel).on_click(move |_, window, app| {
                    cb(idx, window, app);
                }));
            }
            menu
        })
        .into_any_element()
}

pub(in super::super) fn icon_only_option_pill(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    tooltip_label: impl Into<SharedString>,
    selected: bool,
    _cx: &App,
) -> Button {
    let label: SharedString = tooltip_label.into();
    let btn = Button::new(id)
        .small()
        .border_1()
        .h(dialog_input_height())
        .icon(lucide_15_icon(icon))
        .tooltip(label.clone())
        .accessibility_label(label);
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

#[must_use]
pub(in super::super) fn horizontal_align_icon(val: &str) -> IconName {
    match val {
        "center" => IconName::TextAlignCenter,
        "right" | "end" => IconName::TextAlignEnd,
        "both" | "justify" | "distribute" => IconName::TextAlignJustify,
        "decimal" => IconName::Hash,
        "bar" => IconName::SeparatorVertical,
        _ => IconName::TextAlignStart,
    }
}

#[must_use]
pub(in super::super) fn vertical_align_icon(val: &str) -> IconName {
    match val {
        "center" | "middle" => IconName::AlignVerticalJustifyCenter,
        "bottom" => IconName::AlignVerticalJustifyEnd,
        "both" | "justify" => IconName::AlignVerticalSpaceBetween,
        _ => IconName::AlignVerticalJustifyStart,
    }
}

pub(in super::super) fn render_checkbox_line<F>(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    on_toggle: F,
) -> AnyElement
where
    F: Fn(&bool, &mut Window, &mut App) + 'static,
{
    render_checkbox_line_disabled(id, label, checked, false, on_toggle)
}

pub(in super::super) fn render_checkbox_line_disabled<F>(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_toggle: F,
) -> AnyElement
where
    F: Fn(&bool, &mut Window, &mut App) + 'static,
{
    let label_str: SharedString = label.into();
    Checkbox::new(id)
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label_str.clone())
        .child(
            div()
                .w_full()
                .line_height(gpui_kit::relative(1.45))
                .pb(px(2.0))
                .child(label_str),
        )
        .on_click(on_toggle)
        .into_any_element()
}

pub(in super::super) fn dialog_footer_ok_cancel<F1, F2>(
    cat: &Catalog,
    cx: &App,
    on_ok: F1,
    on_cancel: F2,
) -> AnyElement
where
    F1: Fn(&mut Window, &mut App) + 'static,
    F2: Fn(&mut Window, &mut App) + 'static,
{
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                show_mnemonics,
                cx,
            )
            .outline()
            .on_click(move |_, window, app| on_cancel(window, app)),
        )
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-apply",
                Some('A'),
                &cat.translate("common.apply"),
                show_mnemonics,
                cx,
            )
            .primary()
            .on_click(move |_, window, app| on_ok(window, app)),
        )
        .into_any_element()
}

pub(in super::super) fn dialog_footer_close_only<F>(
    cat: &Catalog,
    cx: &App,
    on_close: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-close",
                Some('C'),
                &cat.translate("common.close"),
                show_mnemonics,
                cx,
            )
            .primary()
            .on_click(move |_, window, app| on_close(window, app)),
        )
        .into_any_element()
}
