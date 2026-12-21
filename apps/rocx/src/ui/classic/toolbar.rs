use super::*;

pub(super) fn append_customizable_toolbar_slots(
    mut row: gpui_kit::Stateful<gpui_kit::Div>,
    spec: ToolbarSlotSpec<'_>,
    tb_ctx: &SlotRenderContext<'_>,
    toolbar_custom: Option<&ToolbarCustomizeCallbacks>,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let ToolbarSlotSpec {
        toolbar_id,
        slots,
        enabled_ids,
        vis,
    } = spec;
    let active_drop_idx = toolbar_custom.and_then(|c| {
        c.drag_state
            .as_ref()
            .filter(|d| d.toolbar_id == toolbar_id)
            .map(|d| d.hover_index)
    });
    if let Some(custom) = toolbar_custom {
        reset_toolbar_bounds_slot_count(&custom.item_bounds, toolbar_id, slots.len());
    }
    for (idx, slot) in slots.iter().enumerate() {
        if active_drop_idx == Some(idx) {
            row = row.child(render_toolbar_drop_bar(cx));
        }
        let el = render_projected_slot(slot, tb_ctx, cx);
        let child = match toolbar_custom {
            Some(custom) => {
                wrap_movable_toolbar_slot(el, toolbar_id, slot.descriptor.id, idx, custom)
            }
            None => el,
        };
        // Stop left mouse_down bubbling from interactive buttons/inputs so clicking a slot
        // never initiates a whole-toolbar drag (only non-button toolbar area starts dragging).
        let guarded = div()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(child);
        row = row.child(guarded);
    }
    if let Some(drop_idx) = active_drop_idx
        && drop_idx >= slots.len()
    {
        row = row.child(render_toolbar_drop_bar(cx));
    }
    if let Some(custom) = toolbar_custom {
        let customize_btn = render_toolbar_customize_button(
            toolbar_id,
            enabled_ids,
            tb_ctx.locale,
            vis,
            custom,
        );
        row = row.child(
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(customize_btn),
        );
    }
    row
}

fn render_classic_toolbar_grip(color: gpui_kit::Hsla) -> AnyElement {
    let dot = move || {
        div()
            .w(px(2.0))
            .h(px(2.0))
            .rounded_full()
            .bg(color)
    };
    let col = move || v_flex().gap(px(2.0)).child(dot()).child(dot()).child(dot());
    h_flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .px(px(3.0))
        .py(px(2.0))
        .cursor(gpui_kit::CursorStyle::OpenHand)
        .child(col())
        .child(col())
        .into_any_element()
}

pub(super) fn render_classic_toolbar_segment(
    tb: &ProjectedClassicToolbar,
    row_idx: usize,
    col_idx: usize,
    is_solo_in_row: bool,
    slot_ctx: &SlotRenderContext<'_>,
    tokens: ChromeUiTokens,
    vis: &FeatureVisibility,
    toolbar_custom: Option<&ToolbarCustomizeCallbacks>,
    toolbar_rows: Option<&ClassicToolbarRowCallbacks>,
    cx: &App,
) -> AnyElement {
    let mut tb_ctx = slot_ctx.clone();
    tb_ctx.id_prefix = match tb.id {
        "standard" => "classic-tb-std",
        "formatting" => "classic-tb-fmt",
        "reviewing" => "classic-tb-rev",
        _ => "classic-tb",
    };
    tb_ctx.compact = true;

    let enabled_ids: Vec<String> = tb
        .slots
        .iter()
        .map(|s| s.descriptor.id.to_owned())
        .collect();
    let alt_held = toolbar_custom.is_some_and(|c| c.alt_held);
    let is_dragging_this = toolbar_rows
        .and_then(|tr| tr.drag_state.as_ref())
        .is_some_and(|d| d.active && d.toolbar_id == tb.id);

    let mut seg = h_flex()
        .id(SharedString::from(format!("classic-toolbar-{}", tb.id)))
        .relative()
        .flex_row_dir(cx)
        .flex_wrap()
        .role(Role::Toolbar)
        .aria_label(tb.label.clone())
        .when(is_solo_in_row, |d| d.flex_1().min_w_0())
        .when(!is_solo_in_row, |d| d.flex_none())
        .px_2()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(tokens.ribbon_strip_bg)
        .when(is_dragging_this, |d| d.opacity(0.55))
        .when(!alt_held && toolbar_rows.is_some(), |d| {
            let on_start = Rc::clone(&toolbar_rows.unwrap().on_start_drag);
            let tb_id = tb.id;
            d.cursor(gpui_kit::CursorStyle::OpenHand).on_mouse_down(
                MouseButton::Left,
                move |event, window, app| {
                    on_start(tb_id, event.position, window, app);
                },
            )
        })
        .child(render_classic_toolbar_grip(cx.theme().muted_foreground.opacity(0.65)));

    seg = append_customizable_toolbar_slots(
        seg,
        ToolbarSlotSpec {
            toolbar_id: tb.id,
            slots: &tb.slots,
            enabled_ids: &enabled_ids,
            vis,
        },
        &tb_ctx,
        toolbar_custom,
        cx,
    );

    if let Some(tr) = toolbar_rows {
        let bar_bounds_rc = Rc::clone(&tr.bar_bounds);
        let tb_id = tb.id.to_owned();
        seg = seg.child(
            canvas(
                move |bounds, _, _| {
                    if let Ok(mut guard) = bar_bounds_rc.try_borrow_mut() {
                        guard.push((row_idx, col_idx, tb_id.clone(), bounds));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
    }

    seg.into_any_element()
}

/// Renders the floating toolbar label pill following the cursor during a Classic toolbar drag.
#[must_use]
pub fn render_classic_toolbar_drag_badge(
    drag: &ClassicToolbarDragState,
    locale: Locale,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = CLASSIC_TOOLBARS
        .iter()
        .find(|tb| tb.id == drag.toolbar_id)
        .map(|tb| cat.translate(tb.label_key))
        .unwrap_or_else(|| drag.toolbar_id.to_owned());
    deferred(
        anchored()
            .position(point(drag.current_pos.x + px(12.0), drag.current_pos.y + px(12.0)))
            .anchor(Anchor::TopLeft)
            .snap_to_window()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().popover)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .line_height(gpui_kit::relative(1.35))
                    .text_color(cx.theme().foreground)
                    .shadow_md()
                    .child(label),
            ),
    )
    .with_priority(POPUP_PRIORITY + 1)
    .into_any_element()
}
