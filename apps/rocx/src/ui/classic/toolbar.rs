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
        row = row.child(child);
    }
    if let Some(drop_idx) = active_drop_idx
        && drop_idx >= slots.len()
    {
        row = row.child(render_toolbar_drop_bar(cx));
    }
    if let Some(custom) = toolbar_custom {
        row = row.child(render_toolbar_customize_button(
            toolbar_id,
            enabled_ids,
            tb_ctx.locale,
            vis,
            custom,
        ));
    }
    row
}

pub(super) fn render_classic_toolbar_row(
    tb: &ProjectedClassicToolbar,
    slot_ctx: &SlotRenderContext<'_>,
    tokens: ChromeUiTokens,
    vis: &FeatureVisibility,
    toolbar_custom: Option<&ToolbarCustomizeCallbacks>,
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
    let mut row = h_flex()
        .id(SharedString::from(format!("classic-toolbar-{}", tb.id)))
        .flex_row_dir(cx)
        .flex_wrap()
        .role(Role::Toolbar)
        .aria_label(tb.label.clone())
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(tokens.ribbon_border);

    row = append_customizable_toolbar_slots(
        row,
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

    row.into_any_element()
}
