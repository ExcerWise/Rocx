//! Enhanced `"Borders"` toolbar dropdown with shared 16×16 vector border-target icons,
//! contextual `Inside` target (tables only), and inline line-type selector pills.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex};
use gpui_kit::{
    AnyElement, Bounds, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, Styled as _, canvas, div, fill, point, px, size,
};
use rocx_i18n::{Catalog, catalog};
use serde_json::{Value, json};

use crate::chrome_router::ProjectedSlot;
use crate::ui::dialogs::formatting_dialogs::{
    border_style_stroke_pattern, painted_stroke_option_pill,
};

use super::SlotRenderContext;
use super::presets::{should_attach_slot_dropdown_menu, style_ribbon_dropdown_button};
use super::slot_icon::{lucide_15_icon, slot_icon, slot_tooltip_text};

/// Available border line styles shared across the `"Borders"` toolbar popover and dialogs.
pub const BORDER_STYLE_OPTIONS: &[(&str, &str)] = &[
    ("single", "table.borderStyles.single"),
    ("double", "table.borderStyles.double"),
    ("dashed", "table.borderStyles.dashed"),
    ("dotted", "table.borderStyles.dotted"),
    ("thick", "table.borderStyles.thick"),
];

/// Vector icon variant for border target actions (shared between toolbar menu and dialog).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorderTargetIcon {
    Top,
    Bottom,
    Left,
    Right,
    Outside,
    Inside,
    None,
}

impl BorderTargetIcon {
    /// Returns the localized catalog key for this border target.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Top => "table.borders.top",
            Self::Bottom => "table.borders.bottom",
            Self::Left => "table.borders.left",
            Self::Right => "table.borders.right",
            Self::Outside => "table.borders.outside",
            Self::Inside => "table.borders.inside",
            Self::None => "table.borders.none",
        }
    }

    /// Stable short slug used for GPUI element IDs.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
            Self::Outside => "outside",
            Self::Inside => "inside",
            Self::None => "none",
        }
    }
}

/// Normalizes any border style token to one of the 5 supported styles (`"single"` fallback).
#[must_use]
pub fn normalize_border_style(style: &str) -> &'static str {
    match style {
        "double" => "double",
        "dashed" => "dashed",
        "dotted" => "dotted",
        "thick" => "thick",
        _ => "single",
    }
}

/// Returns the ordered border targets shown in the toolbar dropdown.
/// `Inside` is strictly included only when `in_table == true`.
#[must_use]
pub fn border_targets_for_context(in_table: bool) -> Vec<BorderTargetIcon> {
    let mut targets = vec![
        BorderTargetIcon::Top,
        BorderTargetIcon::Bottom,
        BorderTargetIcon::Left,
        BorderTargetIcon::Right,
        BorderTargetIcon::Outside,
    ];
    if in_table {
        targets.push(BorderTargetIcon::Inside);
    }
    targets.push(BorderTargetIcon::None);
    targets
}

fn border_size_eighths_pt(style: &'static str) -> u32 {
    match style {
        "thick" => 12,
        "double" => 6,
        _ => 4,
    }
}

/// Builds the exact command payload for `paragraph.borders` (`in_table == false`)
/// or `table.cellBorders` (`in_table == true`) using the active line `style`.
#[must_use]
pub fn border_target_payload(target: BorderTargetIcon, in_table: bool, style: &str) -> Value {
    let val = normalize_border_style(style);
    let sz = border_size_eighths_pt(val);

    if in_table {
        let edge = |name: &str, edge_val: &str, edge_sz: u32| {
            json!({
                "edge": name,
                "val": edge_val,
                "sizeEighthsPt": edge_sz,
                "color": "auto"
            })
        };
        let borders = match target {
            BorderTargetIcon::Top => vec![edge("top", val, sz)],
            BorderTargetIcon::Bottom => vec![edge("bottom", val, sz)],
            BorderTargetIcon::Left => vec![edge("left", val, sz)],
            BorderTargetIcon::Right => vec![edge("right", val, sz)],
            BorderTargetIcon::Outside => vec![
                edge("top", val, sz),
                edge("bottom", val, sz),
                edge("left", val, sz),
                edge("right", val, sz),
            ],
            BorderTargetIcon::Inside => vec![edge("insideH", val, sz), edge("insideV", val, sz)],
            BorderTargetIcon::None => vec![
                edge("top", "none", 0),
                edge("bottom", "none", 0),
                edge("left", "none", 0),
                edge("right", "none", 0),
                edge("insideH", "none", 0),
                edge("insideV", "none", 0),
            ],
        };
        json!({ "borders": borders })
    } else {
        let edge = |name: &str| {
            json!({
                "edge": name,
                "val": val,
                "sizeEighthsPt": sz,
                "spacePt": 1,
                "color": "auto"
            })
        };
        let edges = match target {
            BorderTargetIcon::Top => vec![edge("top")],
            BorderTargetIcon::Bottom => vec![edge("bottom")],
            BorderTargetIcon::Left => vec![edge("left")],
            BorderTargetIcon::Right => vec![edge("right")],
            BorderTargetIcon::Outside => {
                vec![edge("top"), edge("bottom"), edge("left"), edge("right")]
            }
            BorderTargetIcon::Inside => vec![edge("between")],
            BorderTargetIcon::None => Vec::new(),
        };
        json!({ "edges": edges })
    }
}

/// Paints a crisp 16×16 vector border-target icon using GPUI `canvas(...)` quads:
/// a subtle dashed/muted frame showing possible edges, bold solid lines for active edge(s),
/// and a diagonal slash/X for `BorderTargetIcon::None`.
#[must_use]
pub(in crate::ui) fn paint_border_target_icon(
    target: BorderTargetIcon,
    active_color: Hsla,
    muted_color: Hsla,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x0 = f32::from(bounds.origin.x) + 1.5;
            let y0 = f32::from(bounds.origin.y) + 1.5;
            let side =
                (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) - 3.0).max(8.0);
            let x1 = x0 + side;
            let y1 = y0 + side;
            let mid_x = x0 + side * 0.5;
            let mid_y = y0 + side * 0.5;
            let dash_t = 1.0_f32;
            let solid_t = 2.0_f32;

            let paint_dashed_h = |y: f32, col: Hsla, window: &mut gpui_kit::Window| {
                let mut cur = x0;
                while cur < x1 {
                    let seg = 2.2_f32.min(x1 - cur);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(cur), px(y - dash_t * 0.5)),
                            size(px(seg), px(dash_t)),
                        ),
                        col,
                    ));
                    cur += 4.0;
                }
            };
            let paint_dashed_v = |x: f32, col: Hsla, window: &mut gpui_kit::Window| {
                let mut cur = y0;
                while cur < y1 {
                    let seg = 2.2_f32.min(y1 - cur);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(x - dash_t * 0.5), px(cur)),
                            size(px(dash_t), px(seg)),
                        ),
                        col,
                    ));
                    cur += 4.0;
                }
            };
            let paint_solid_h = |y: f32, col: Hsla, window: &mut gpui_kit::Window| {
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(x0 - 0.5), px(y - solid_t * 0.5)),
                        size(px(side + 1.0), px(solid_t)),
                    ),
                    col,
                ));
            };
            let paint_solid_v = |x: f32, col: Hsla, window: &mut gpui_kit::Window| {
                window.paint_quad(fill(
                    Bounds::new(
                        point(px(x - solid_t * 0.5), px(y0 - 0.5)),
                        size(px(solid_t), px(side + 1.0)),
                    ),
                    col,
                ));
            };

            // Muted outer dashed frame + faint interior cross
            paint_dashed_h(y0, muted_color, window);
            paint_dashed_h(y1, muted_color, window);
            paint_dashed_v(x0, muted_color, window);
            paint_dashed_v(x1, muted_color, window);
            paint_dashed_h(mid_y, muted_color.opacity(0.6), window);
            paint_dashed_v(mid_x, muted_color.opacity(0.6), window);

            match target {
                BorderTargetIcon::Top => paint_solid_h(y0, active_color, window),
                BorderTargetIcon::Bottom => paint_solid_h(y1, active_color, window),
                BorderTargetIcon::Left => paint_solid_v(x0, active_color, window),
                BorderTargetIcon::Right => paint_solid_v(x1, active_color, window),
                BorderTargetIcon::Outside => {
                    paint_solid_h(y0, active_color, window);
                    paint_solid_h(y1, active_color, window);
                    paint_solid_v(x0, active_color, window);
                    paint_solid_v(x1, active_color, window);
                }
                BorderTargetIcon::Inside => {
                    paint_solid_h(mid_y, active_color, window);
                    paint_solid_v(mid_x, active_color, window);
                }
                BorderTargetIcon::None => {
                    // Subtle X across the interior indicating cleared/no borders.
                    let steps = 7usize;
                    let dot = 1.6_f32;
                    for i in 0..=steps {
                        let t = i as f32 / steps as f32;
                        let dx = x0 + 2.0 + (side - 4.0) * t;
                        let dy1 = y0 + 2.0 + (side - 4.0) * t;
                        let dy2 = y1 - 2.0 - (side - 4.0) * t;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(dx - dot * 0.5), px(dy1 - dot * 0.5)),
                                size(px(dot), px(dot)),
                            ),
                            active_color.opacity(0.85),
                        ));
                        window.paint_quad(fill(
                            Bounds::new(
                                point(px(dx - dot * 0.5), px(dy2 - dot * 0.5)),
                                size(px(dot), px(dot)),
                            ),
                            active_color.opacity(0.85),
                        ));
                    }
                }
            }
        },
    )
    .w(px(16.0))
    .h(px(16.0))
    .flex_none()
    .into_any_element()
}

pub(super) fn render_borders_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let in_table = ctx.in_table;
    let dispatch_slot_id: &'static str = if in_table {
        "table.cellBorders"
    } else {
        "paragraph.borders"
    };
    let initial_style = normalize_border_style(ctx.active_border_style);
    let dispatch = Rc::clone(&ctx.on_slot);
    let on_set_style = ctx.on_set_border_style.clone();
    let loc = cat.locale();
    let id_prefix = ctx.id_prefix;

    btn.dropdown_menu(move |mut menu: PopupMenu, _, menu_cx| {
        let local_cat = catalog(loc);
        let selected_style = Rc::new(Cell::new(initial_style));
        let menu_weak = menu_cx.entity().downgrade();

        let primary_targets = [
            BorderTargetIcon::Top,
            BorderTargetIcon::Bottom,
            BorderTargetIcon::Left,
            BorderTargetIcon::Right,
        ];
        for target in primary_targets {
            menu = add_border_target_item(
                menu,
                id_prefix,
                target,
                in_table,
                dispatch_slot_id,
                &local_cat.translate(target.label_key()),
                Rc::clone(&selected_style),
                Rc::clone(&dispatch),
            );
        }

        menu = menu.separator();

        let mut secondary_targets = vec![BorderTargetIcon::Outside];
        if in_table {
            secondary_targets.push(BorderTargetIcon::Inside);
        }
        secondary_targets.push(BorderTargetIcon::None);
        for target in secondary_targets {
            menu = add_border_target_item(
                menu,
                id_prefix,
                target,
                in_table,
                dispatch_slot_id,
                &local_cat.translate(target.label_key()),
                Rc::clone(&selected_style),
                Rc::clone(&dispatch),
            );
        }

        menu = menu.separator();

        let style_labels: Vec<(&'static str, String)> = BORDER_STYLE_OPTIONS
            .iter()
            .map(|&(val, key)| (val, local_cat.translate(key)))
            .collect();
        let style_cell = Rc::clone(&selected_style);
        let set_style_cb = on_set_style.clone();
        let mw = menu_weak;
        let styles_row = PopupMenuItem::element(move |_, cx| {
            let cur_style = style_cell.get();
            let mut row = h_flex()
                .id(SharedString::from(format!("{id_prefix}-borders-style-row")))
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .px_1()
                .py_0p5()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                });
            for (val, label) in &style_labels {
                let sc = Rc::clone(&style_cell);
                let cb = set_style_cb.clone();
                let mw_btn = mw.clone();
                let style_val = *val;
                row = row.child(
                    painted_stroke_option_pill(
                        SharedString::from(format!("{id_prefix}-borders-style-{style_val}")),
                        border_style_stroke_pattern(style_val),
                        label.clone(),
                        cur_style == style_val,
                        cx,
                    )
                    .on_click(move |_, window, app| {
                        sc.set(style_val);
                        if let Some(ref set_cb) = cb {
                            set_cb(style_val, window, app);
                        }
                        let _ = mw_btn.update(app, |_, mc| mc.notify());
                        app.stop_propagation();
                    }),
                );
            }
            row
        });
        menu = menu.item(styles_row);
        menu
    })
    .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn add_border_target_item(
    menu: PopupMenu,
    id_prefix: &'static str,
    target: BorderTargetIcon,
    in_table: bool,
    dispatch_slot_id: &'static str,
    label: &str,
    selected_style: Rc<Cell<&'static str>>,
    dispatch: super::SlotDispatcher,
) -> PopupMenu {
    let text = label.to_owned();
    let item_id = format!("{id_prefix}-border-tgt-{}", target.slug());
    menu.item(
        PopupMenuItem::element(move |_, cx| {
            let fg = cx.theme().foreground;
            let muted = cx.theme().muted_foreground;
            h_flex()
                .id(SharedString::from(item_id.clone()))
                .flex_1()
                .w_full()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(paint_border_target_icon(target, fg, muted))
                .child(div().text_xs().child(text.clone()))
        })
        .on_click(move |_, window, cx| {
            let style = selected_style.get();
            let payload = border_target_payload(target, in_table, style);
            dispatch(dispatch_slot_id, Some(payload), window, cx);
        }),
    )
}
