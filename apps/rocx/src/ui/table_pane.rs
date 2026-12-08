#![forbid(unsafe_code)]

//! Contextual Table Settings side pane (`ActivePanel::TableSettings`).

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use rocx_commands::EditorSession;
use rocx_contracts::NodeId;
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, StyleKind, list_styles};
use serde_json::{Value, json};

use crate::measurement::{MeasurementSystem, format_length};
use crate::state::{ActiveDialog, ActivePanel};
use crate::ui::dialogs::color_picker::{
    ColorPickerDispatcher, ColorPickerTarget, parse_hex_rgb, render_dialog_color_selector,
};
use crate::ui::ribbon::{PaneCommandDispatcher, SidePaneLogicalDividerEdge, pane_header};
use crate::ui::slot_widgets::{
    CustomUiDispatcher, SlotDispatcher, lucide_15_icon, shading_color_swatches, text_color_swatches,
};
use crate::ui::status_bar::{find_wml_child, story_part_ref};
use crate::ui::theme::ChromeUiTokens;

const TWIPS_PER_PT: f64 = 20.0;

/// Style look toggles exposed by the Table sidebar (`Rows` / `Columns` groups).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLookFlagsModel {
    pub header_row: bool,
    pub total_row: bool,
    pub banded_rows: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub banded_columns: bool,
}

impl Default for TableLookFlagsModel {
    fn default() -> Self {
        Self {
            header_row: true,
            total_row: false,
            banded_rows: true,
            first_column: false,
            last_column: false,
            banded_columns: false,
        }
    }
}

impl TableLookFlagsModel {
    /// Serializes these look toggles for `table.advancedProperties` `look` payload.
    #[must_use]
    pub fn to_look_json(self) -> Value {
        json!({
            "firstRow": self.header_row,
            "lastRow": self.total_row,
            "noHBand": !self.banded_rows,
            "firstColumn": self.first_column,
            "lastColumn": self.last_column,
            "noVBand": !self.banded_columns,
        })
    }
}

/// Snapshot of the active table, row, column, and cell for [`ActivePanel::TableSettings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSidebarModel {
    pub table_id: NodeId,
    pub row_id: Option<NodeId>,
    pub cell_id: Option<NodeId>,
    pub col_index: usize,
    pub col_count: usize,
    pub look: TableLookFlagsModel,
    pub style_id: Option<String>,
    pub auto_fit: bool,
    pub row_height_twips: Option<i32>,
    pub col_width_twips: Option<i32>,
    pub repeat_header_row: bool,
    pub cell_h_align: String,
    pub cell_v_align: String,
    pub cell_fill_hex: String,
    pub doc_table_styles: Vec<(String, String)>,
}

fn parse_wml_bool_attr(el: &OoxmlElement, name: &str) -> Option<bool> {
    el.wml_attr(name).map(|v| matches!(v, "1" | "true" | "on"))
}

fn parse_tbl_look_model(tbl_pr: &OoxmlElement) -> TableLookFlagsModel {
    let Some(look_el) = find_wml_child(tbl_pr, "tblLook") else {
        return TableLookFlagsModel::default();
    };
    let mask = look_el
        .wml_attr("val")
        .and_then(|s| u16::from_str_radix(s, 16).ok())
        .unwrap_or(0);
    let header_row = parse_wml_bool_attr(look_el, "firstRow").unwrap_or((mask & 0x0020) != 0);
    let total_row = parse_wml_bool_attr(look_el, "lastRow").unwrap_or((mask & 0x0040) != 0);
    let first_column = parse_wml_bool_attr(look_el, "firstColumn").unwrap_or((mask & 0x0080) != 0);
    let last_column = parse_wml_bool_attr(look_el, "lastColumn").unwrap_or((mask & 0x0100) != 0);
    let no_h_band = parse_wml_bool_attr(look_el, "noHBand").unwrap_or((mask & 0x0200) != 0);
    let no_v_band = parse_wml_bool_attr(look_el, "noVBand").unwrap_or((mask & 0x0400) != 0);
    TableLookFlagsModel {
        header_row,
        total_row,
        banded_rows: !no_h_band,
        first_column,
        last_column,
        banded_columns: !no_v_band,
    }
}

/// Returns the enclosing `<w:tbl>` [`NodeId`] if the current selection/caret is inside a table.
#[must_use]
pub fn active_table_node_id(session: &EditorSession) -> Option<NodeId> {
    let part = story_part_ref(session.package(), session.selection().story())?;
    if let Some(&first_cell) = session.selection().table_cells().first() {
        return find_enclosing_table_for_cell(&part.root, first_cell).map(|t| t.id);
    }
    let para_id = session.ordered_selection().start.paragraph_id;
    find_enclosing_table_for_para(&part.root, para_id).map(|(t, _, _)| t.id)
}

fn find_enclosing_table_for_cell(root: &OoxmlElement, cell_id: NodeId) -> Option<&OoxmlElement> {
    fn walk<'a>(
        el: &'a OoxmlElement,
        target: NodeId,
        cur_tbl: Option<&'a OoxmlElement>,
    ) -> Option<&'a OoxmlElement> {
        let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
            Some(el)
        } else {
            cur_tbl
        };
        if el.id == target {
            return next_tbl;
        }
        for c in &el.children {
            if let OoxmlNode::Element(ce) = c
                && let Some(found) = walk(ce, target, next_tbl)
            {
                return Some(found);
            }
        }
        None
    }
    walk(root, cell_id, None)
}

fn find_enclosing_table_for_para(
    root: &OoxmlElement,
    para_id: NodeId,
) -> Option<(&OoxmlElement, Option<&OoxmlElement>, Option<&OoxmlElement>)> {
    fn walk<'a>(
        el: &'a OoxmlElement,
        para_id: NodeId,
        cur_tbl: Option<&'a OoxmlElement>,
        cur_row: Option<&'a OoxmlElement>,
        cur_cell: Option<&'a OoxmlElement>,
    ) -> Option<(
        &'a OoxmlElement,
        Option<&'a OoxmlElement>,
        Option<&'a OoxmlElement>,
    )> {
        if el.id == para_id {
            return cur_tbl.map(|t| (t, cur_row, cur_cell));
        }
        let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
            Some(el)
        } else {
            cur_tbl
        };
        let next_row = if el.kind == NodeKind::TableRow || el.is_wml("tr") {
            Some(el)
        } else {
            cur_row
        };
        let next_cell = if el.kind == NodeKind::TableCell || el.is_wml("tc") {
            Some(el)
        } else {
            cur_cell
        };
        for c in &el.children {
            if let OoxmlNode::Element(ce) = c
                && let Some(found) = walk(ce, para_id, next_tbl, next_row, next_cell)
            {
                return Some(found);
            }
        }
        None
    }
    walk(root, para_id, None, None, None)
}

fn resolve_col_index(row: Option<&OoxmlElement>, cell_id: Option<NodeId>) -> usize {
    let (Some(r), Some(cid)) = (row, cell_id) else {
        return 0;
    };
    r.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell)
        .position(|tc| tc.id == cid)
        .unwrap_or(0)
}

impl TableSidebarModel {
    /// Extracts the live [`TableSidebarModel`] for the current caret/selection, or `None` outside tables.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Option<Self> {
        let part = story_part_ref(session.package(), session.selection().story())?;
        let para_id = session.ordered_selection().start.paragraph_id;
        let (tbl, row_opt, cell_opt) = find_enclosing_table_for_para(&part.root, para_id)?;
        let tbl_pr = find_wml_child(tbl, "tblPr");
        let look = tbl_pr.map_or_else(TableLookFlagsModel::default, parse_tbl_look_model);
        let style_id = tbl_pr
            .and_then(|p| find_wml_child(p, "tblStyle"))
            .and_then(|e| e.wml_attr("val"))
            .map(ToOwned::to_owned);
        let auto_fit = tbl_pr
            .and_then(|p| find_wml_child(p, "tblLayout"))
            .is_none_or(|e| e.wml_attr("type").unwrap_or("autofit") != "fixed");

        let grid_widths: Vec<i32> = find_wml_child(tbl, "tblGrid")
            .map(|grid| {
                grid.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("gridCol"))
                    .filter_map(|e| e.wml_attr("w").and_then(|s| s.parse::<i32>().ok()))
                    .collect()
            })
            .unwrap_or_default();
        let col_index = resolve_col_index(row_opt, cell_opt.map(|c| c.id));
        let col_width_twips = grid_widths.get(col_index).copied();

        let tr_pr = row_opt.and_then(|r| find_wml_child(r, "trPr"));
        let repeat_header_row = tr_pr.is_some_and(|p| find_wml_child(p, "tblHeader").is_some());
        let row_height_twips = tr_pr
            .and_then(|p| find_wml_child(p, "trHeight"))
            .and_then(|e| e.wml_attr("val").and_then(|s| s.parse::<i32>().ok()));

        let tc_pr = cell_opt.and_then(|c| find_wml_child(c, "tcPr"));
        let cell_v_align = tc_pr
            .and_then(|p| find_wml_child(p, "vAlign"))
            .and_then(|e| e.wml_attr("val"))
            .filter(|v| matches!(*v, "top" | "center" | "bottom"))
            .unwrap_or("top")
            .to_owned();
        let cell_fill_hex = tc_pr
            .and_then(|p| find_wml_child(p, "shd"))
            .and_then(|e| e.wml_attr("fill"))
            .filter(|hex| hex.len() == 6)
            .map_or_else(|| "clear".to_owned(), str::to_ascii_uppercase);
        let cell_h_align = cell_opt
            .and_then(|c| {
                c.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::Paragraph)
            })
            .and_then(|p| find_wml_child(p, "pPr"))
            .and_then(|p| find_wml_child(p, "jc"))
            .and_then(|e| e.wml_attr("val"))
            .filter(|v| matches!(*v, "left" | "center" | "right" | "both"))
            .unwrap_or("left")
            .to_owned();

        let doc_table_styles = list_styles(session.package())
            .into_iter()
            .filter(|s| s.kind == StyleKind::Table)
            .map(|s| {
                let name = if s.name.is_empty() {
                    s.style_id.clone()
                } else {
                    s.name
                };
                (s.style_id, name)
            })
            .collect();

        Some(Self {
            table_id: tbl.id,
            row_id: row_opt.map(|r| r.id),
            cell_id: cell_opt.map(|c| c.id),
            col_index,
            col_count: grid_widths.len().max(1),
            look,
            style_id,
            auto_fit,
            row_height_twips,
            col_width_twips,
            repeat_header_row,
            cell_h_align,
            cell_v_align,
            cell_fill_hex,
            doc_table_styles,
        })
    }
}

/// Callback opening a modal dialog from inside the contextual Table sidepanel.
pub type OpenDialogCallback = Rc<dyn Fn(ActiveDialog, &mut Window, &mut App)>;

/// Callback storing UI-local border style selection for the contextual Table sidepanel.
pub type BorderStyleSelectCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Props required to render [`ActivePanel::TableSettings`].
pub struct TablePaneProps<'a> {
    pub locale: Locale,
    pub measurement_system: MeasurementSystem,
    pub model: Option<&'a TableSidebarModel>,
    pub border_style: &'a str,
    pub border_color_hex: &'a str,
    pub cell_fill_hex: &'a str,
    pub show_advanced_tables: bool,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_pane_command: PaneCommandDispatcher,
    pub on_open_color_picker: Option<ColorPickerDispatcher>,
    pub on_set_border_style: BorderStyleSelectCallback,
    pub on_open_dialog: OpenDialogCallback,
    pub on_close: CustomUiDispatcher,
}

fn section_divider(tokens: ChromeUiTokens) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(tokens.ribbon_border)
        .into_any_element()
}

fn section_label(text: String, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(text)
        .into_any_element()
}

fn dispatch_look_toggle(
    model: &TableSidebarModel,
    next_look: TableLookFlagsModel,
    on_cmd: &PaneCommandDispatcher,
    window: &mut Window,
    cx: &mut App,
) {
    on_cmd(
        "table.advancedProperties",
        json!({
            "tableId": model.table_id.0,
            "look": next_look.to_look_json(),
        }),
        window,
        cx,
    );
}

fn render_look_section(props: &TablePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let Some(m) = props.model else {
        return div().into_any_element();
    };
    let rows_group = v_flex()
        .flex_1()
        .gap_1()
        .child(section_label(cat.translate("tableSidebar.rows"), cx))
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-hdr-row")
                .label(cat.translate("tableSidebar.header"))
                .checked(m.look.header_row)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.header_row = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        })
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-tot-row")
                .label(cat.translate("tableSidebar.total"))
                .checked(m.look.total_row)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.total_row = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        })
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-band-rows")
                .label(cat.translate("tableSidebar.banded"))
                .checked(m.look.banded_rows)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.banded_rows = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        });

    let cols_group = v_flex()
        .flex_1()
        .gap_1()
        .child(section_label(cat.translate("tableSidebar.columns"), cx))
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-first-col")
                .label(cat.translate("tableSidebar.first"))
                .checked(m.look.first_column)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.first_column = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        })
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-last-col")
                .label(cat.translate("tableSidebar.last"))
                .checked(m.look.last_column)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.last_column = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        })
        .child({
            let m2 = m.clone();
            let cb = Rc::clone(&props.on_pane_command);
            Checkbox::new("tbl-sb-band-cols")
                .label(cat.translate("tableSidebar.banded"))
                .checked(m.look.banded_columns)
                .on_click(move |checked, window, cx| {
                    let mut next = m2.look;
                    next.banded_columns = *checked;
                    dispatch_look_toggle(&m2, next, &cb, window, cx);
                })
        });

    h_flex()
        .w_full()
        .flex_row_dir(cx)
        .items_start()
        .gap_2()
        .child(rows_group)
        .child(cols_group)
        .into_any_element()
}

fn mini_template_preview(accent: u32, band: u32, cx: &App) -> AnyElement {
    let row = |bg: u32| {
        h_flex()
            .gap_0p5()
            .child(div().w(px(7.0)).h(px(4.0)).bg(rgb(bg)))
            .child(div().w(px(7.0)).h(px(4.0)).bg(rgb(bg)))
    };
    v_flex()
        .p(px(1.5))
        .gap_0p5()
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(rgb(0xFFFFFF))
        .child(row(accent))
        .child(row(band))
        .child(row(0xFFFFFF))
        .into_any_element()
}

fn render_template_section(props: &TablePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let Some(m) = props.model else {
        return div().into_any_element();
    };
    let table_id = m.table_id.0;
    let active_label = m.style_id.as_deref().unwrap_or("TableGrid").to_owned();
    let presets: [(&str, u32, u32); 5] = [
        ("TableGrid", 0xFFFFFF, 0xF2F4F7),
        ("PlainTable1", 0x334155, 0xF1F5F9),
        ("GridTable4-Accent1", 0x2F5597, 0xD9E2F3),
        ("GridTable4-Accent2", 0xC55A11, 0xFBE5D6),
        ("GridTable4-Accent6", 0x548235, 0xE2EFDA),
    ];
    let mut all_opts: Vec<(String, String, u32, u32)> = presets
        .iter()
        .map(|&(id, acc, band)| (id.to_owned(), id.to_owned(), acc, band))
        .collect();
    for (sid, name) in &m.doc_table_styles {
        if !presets.iter().any(|(id, _, _)| *id == sid.as_str()) {
            all_opts.push((sid.clone(), name.clone(), 0x4472C4, 0xE8EEF5));
        }
    }
    let cb = Rc::clone(&props.on_pane_command);
    v_flex()
        .w_full()
        .gap_1()
        .child(section_label(
            cat.translate("tableSidebar.selectTemplate"),
            cx,
        ))
        .child(
            Button::new("tbl-sb-template-dd")
                .small()
                .outline()
                .w_full()
                .child(
                    h_flex()
                        .w_full()
                        .flex_row_dir(cx)
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1p5()
                                .child(mini_template_preview(0x2F5597, 0xD9E2F3, cx))
                                .child(div().text_xs().truncate().child(active_label)),
                        )
                        .child(lucide_15_icon(IconName::ChevronDown)),
                )
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (style_id, display, acc, band) in &all_opts {
                        let d = Rc::clone(&cb);
                        let sid = style_id.clone();
                        let label = display.clone();
                        let (a, b) = (*acc, *band);
                        let item = PopupMenuItem::element(move |_, cx| {
                            h_flex()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_2()
                                .child(mini_template_preview(a, b, cx))
                                .child(div().text_xs().child(label.clone()))
                        })
                        .on_click(move |_, window, cx| {
                            d(
                                "table.properties",
                                json!({ "tableId": table_id, "styleId": sid }),
                                window,
                                cx,
                            );
                        });
                        menu = menu.item(item);
                    }
                    menu
                }),
        )
        .into_any_element()
}

fn border_edges_payload(edges: &[&str], val: &str, color: &str) -> Vec<Value> {
    let col = if parse_hex_rgb(color).is_some() {
        color
            .strip_prefix('#')
            .unwrap_or(color)
            .to_ascii_uppercase()
    } else {
        "000000".to_owned()
    };
    edges
        .iter()
        .map(|edge| {
            json!({
                "edge": edge,
                "val": val,
                "sizeEighthsPt": 4,
                "spacePt": 0,
                "color": col,
            })
        })
        .collect()
}

fn render_borders_section(props: &TablePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let bdr_style = if props.border_style.is_empty() {
        "single"
    } else {
        props.border_style
    };
    let bdr_color = if props.border_color_hex.is_empty() {
        "000000"
    } else {
        props.border_color_hex
    };
    let style_options = [
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
        ("thick", cat.translate("table.borderStyles.thick")),
    ];
    let on_style = Rc::clone(&props.on_set_border_style);
    let style_dd = Button::new("tbl-sb-bdr-style")
        .small()
        .outline()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(div().text_xs().child(bdr_style.to_owned()))
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for (val, label) in &style_options {
                let s = (*val).to_owned();
                let cb = Rc::clone(&on_style);
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .on_click(move |_, window, cx| cb(s.clone(), window, cx)),
                );
            }
            menu
        });

    let open_picker = props.on_open_color_picker.clone();
    let cur_b_col = bdr_color.to_owned();
    let border_color_btn = render_dialog_color_selector(
        "tbl-sb-bdr-color",
        bdr_color,
        text_color_swatches(),
        cat,
        {
            let cb = Rc::clone(&props.on_pane_command);
            let bs = bdr_style.to_owned();
            move |hex, window, cx| {
                let edges = border_edges_payload(
                    &["top", "left", "bottom", "right", "insideH", "insideV"],
                    &bs,
                    &hex,
                );
                cb("table.cellBorders", json!({ "borders": edges }), window, cx);
            }
        },
        move |window, cx| {
            if let Some(picker) = open_picker.as_ref() {
                picker(
                    ColorPickerTarget::TablePaneBorder,
                    Some(cur_b_col.clone()),
                    window,
                    cx,
                );
            }
        },
        cx,
    );

    let targets: [(&str, &str, &[&str], bool); 10] = [
        (
            "all",
            "All",
            &["top", "left", "bottom", "right", "insideH", "insideV"],
            false,
        ),
        ("in", "In", &["insideH", "insideV"], false),
        ("inH", "H", &["insideH"], false),
        ("inV", "V", &["insideV"], false),
        ("out", "Box", &["top", "left", "bottom", "right"], false),
        ("top", "T", &["top"], false),
        ("bot", "B", &["bottom"], false),
        ("left", "L", &["left"], false),
        ("right", "R", &["right"], false),
        (
            "none",
            "0",
            &["top", "left", "bottom", "right", "insideH", "insideV"],
            true,
        ),
    ];
    let mut grid_top = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    let mut grid_bot = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, (id, short_lbl, edges, clear)) in targets.into_iter().enumerate() {
        let cb = Rc::clone(&props.on_pane_command);
        let style_tok = if clear { "none" } else { bdr_style }.to_owned();
        let col_tok = bdr_color.to_owned();
        let btn = Button::new(SharedString::from(format!("tbl-sb-bdr-{id}")))
            .xsmall()
            .outline()
            .label(short_lbl)
            .on_click(move |_, window, cx| {
                let payload = border_edges_payload(edges, &style_tok, &col_tok);
                cb(
                    "table.cellBorders",
                    json!({ "borders": payload }),
                    window,
                    cx,
                );
            });
        if idx < 4 {
            grid_top = grid_top.child(btn);
        } else {
            grid_bot = grid_bot.child(btn);
        }
    }

    let bg_hex = props
        .model
        .map_or(props.cell_fill_hex, |m| m.cell_fill_hex.as_str());
    let bg_picker = props.on_open_color_picker.clone();
    let cur_bg = bg_hex.to_owned();
    let bg_color_btn = render_dialog_color_selector(
        "tbl-sb-bg-color",
        bg_hex,
        shading_color_swatches(),
        cat,
        {
            let cb = Rc::clone(&props.on_pane_command);
            move |hex, window, cx| {
                cb("table.cellFill", json!({ "fillHex": hex }), window, cx);
            }
        },
        move |window, cx| {
            if let Some(picker) = bg_picker.as_ref() {
                picker(
                    ColorPickerTarget::TablePaneBackground,
                    Some(cur_bg.clone()),
                    window,
                    cx,
                );
            }
        },
        cx,
    );

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_label(cat.translate("tableSidebar.borders"), cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_1()
                .child(style_dd)
                .child(border_color_btn),
        )
        .child(grid_top)
        .child(grid_bot)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .pt_1()
                .child(section_label(cat.translate("tableSidebar.background"), cx))
                .child(bg_color_btn),
        )
        .into_any_element()
}

fn render_rows_cols_actions_section(
    props: &TablePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_slot = Rc::clone(&props.on_slot);
    let on_open_dlg = Rc::clone(&props.on_open_dialog);
    let actions = [
        (
            "table.insertRowAbove",
            cat.translate("table.insertRowAbove"),
        ),
        (
            "table.insertRowBelow",
            cat.translate("table.insertRowBelow"),
        ),
        (
            "table.insertColumnLeft",
            cat.translate("table.insertColumnLeft"),
        ),
        (
            "table.insertColumnRight",
            cat.translate("table.insertColumnRight"),
        ),
        ("table.deleteRow", cat.translate("table.deleteRow")),
        ("table.deleteColumn", cat.translate("table.deleteColumn")),
        ("table.mergeCells", cat.translate("table.mergeCells")),
    ];
    let split_label =
        crate::chrome_router::ensure_menu_ellipsis(cat.translate("dialogs.splitCell.title"));

    v_flex()
        .w_full()
        .gap_1()
        .child(section_label(
            cat.translate("tableSidebar.rowsAndColumns"),
            cx,
        ))
        .child(
            Button::new("tbl-sb-rc-dd")
                .small()
                .outline()
                .w_full()
                .child(
                    h_flex()
                        .w_full()
                        .flex_row_dir(cx)
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .child(cat.translate("tableSidebar.rowsAndColumns")),
                        )
                        .child(lucide_15_icon(IconName::ChevronDown)),
                )
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    for (slot_id, label) in &actions {
                        let d = Rc::clone(&on_slot);
                        let sid = *slot_id;
                        menu = menu.item(PopupMenuItem::new(label.clone()).on_click(
                            move |_, window, cx| {
                                d(sid, None, window, cx);
                            },
                        ));
                    }
                    let dlg_cb = Rc::clone(&on_open_dlg);
                    menu.separator()
                        .item(PopupMenuItem::new(split_label.clone()).on_click(
                            move |_, window, cx| {
                                dlg_cb(ActiveDialog::SplitCell, window, cx);
                            },
                        ))
                }),
        )
        .into_any_element()
}

fn render_size_and_alignment_section(
    props: &TablePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let Some(m) = props.model else {
        return div().into_any_element();
    };
    let unit = props.measurement_system.default_length_unit();
    let h_twips = m.row_height_twips.unwrap_or(400);
    let w_twips = m.col_width_twips.unwrap_or(2400);
    let h_text = format_length(f64::from(h_twips) / TWIPS_PER_PT, unit);
    let w_text = format_length(f64::from(w_twips) / TWIPS_PER_PT, unit);

    let step_row_h = |id: &'static str, lbl: &'static str, delta_twips: i32| {
        let cb = Rc::clone(&props.on_pane_command);
        let next_h = (h_twips + delta_twips).clamp(120, 31_680);
        Button::new(id)
            .xsmall()
            .outline()
            .label(lbl)
            .on_click(move |_, window, cx| {
                cb(
                    "table.rowHeight",
                    json!({ "heightTwips": next_h, "rule": "atLeast" }),
                    window,
                    cx,
                );
            })
    };
    let step_col_w = |id: &'static str, lbl: &'static str, delta_twips: i32| {
        let cb = Rc::clone(&props.on_pane_command);
        let tid = m.table_id.0;
        let col_idx = m.col_index;
        let next_w = (w_twips + delta_twips).clamp(240, 20_000);
        Button::new(id)
            .xsmall()
            .outline()
            .label(lbl)
            .on_click(move |_, window, cx| {
                cb(
                    "table.columnProperties",
                    json!({
                        "tableId": tid,
                        "colIndex": col_idx,
                        "widthVal": next_w,
                        "widthUnit": "dxa",
                    }),
                    window,
                    cx,
                );
            })
    };

    let dist_r_cb = Rc::clone(&props.on_pane_command);
    let dist_c_cb = Rc::clone(&props.on_pane_command);
    let tid = m.table_id.0;

    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (id, icon, val) in [
        ("tbl-sb-ha-l", IconName::TextAlignStart, "left"),
        ("tbl-sb-ha-c", IconName::TextAlignCenter, "center"),
        ("tbl-sb-ha-r", IconName::TextAlignEnd, "right"),
        ("tbl-sb-ha-j", IconName::TextAlignJustify, "both"),
    ] {
        let cb = Rc::clone(&props.on_pane_command);
        let active = m.cell_h_align == val;
        let btn = if active {
            Button::new(id).xsmall().primary()
        } else {
            Button::new(id).xsmall().outline()
        };
        align_row = align_row.child(btn.child(lucide_15_icon(icon)).on_click(
            move |_, window, cx| {
                cb("table.cellAlign", json!({ "hAlign": val }), window, cx);
            },
        ));
    }
    for (id, lbl, val) in [
        ("tbl-sb-va-t", "T", "top"),
        ("tbl-sb-va-m", "M", "center"),
        ("tbl-sb-va-b", "B", "bottom"),
    ] {
        let cb = Rc::clone(&props.on_pane_command);
        let active = m.cell_v_align == val;
        let btn = if active {
            Button::new(id).xsmall().primary()
        } else {
            Button::new(id).xsmall().outline()
        };
        align_row = align_row.child(btn.label(lbl).on_click(move |_, window, cx| {
            cb("table.cellAlign", json!({ "align": val }), window, cx);
        }));
    }

    let af_cb = Rc::clone(&props.on_pane_command);
    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_label(cat.translate("tableSidebar.sizeSection"), cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .child(cat.translate("tableAdvanced.rowHeight")),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .child(step_row_h("tbl-sb-rh-dec", "-", -144))
                        .child(div().text_xs().min_w(px(56.0)).child(h_text))
                        .child(step_row_h("tbl-sb-rh-inc", "+", 144))
                        .child(
                            Button::new("tbl-sb-dist-rows")
                                .xsmall()
                                .outline()
                                .label(cat.translate("tableSidebar.distribute"))
                                .on_click(move |_, window, cx| {
                                    dist_r_cb(
                                        "table.distributeRows",
                                        json!({ "tableId": tid }),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_1()
                .child(div().text_xs().child(cat.translate("tableSidebar.width")))
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .child(step_col_w("tbl-sb-cw-dec", "-", -240))
                        .child(div().text_xs().min_w(px(56.0)).child(w_text))
                        .child(step_col_w("tbl-sb-cw-inc", "+", 240))
                        .child(
                            Button::new("tbl-sb-dist-cols")
                                .xsmall()
                                .outline()
                                .label(cat.translate("tableSidebar.distribute"))
                                .on_click(move |_, window, cx| {
                                    dist_c_cb(
                                        "table.distributeColumns",
                                        json!({ "tableId": tid }),
                                        window,
                                        cx,
                                    );
                                }),
                        ),
                ),
        )
        .child(
            Checkbox::new("tbl-sb-autofit")
                .label(cat.translate("tableAdvanced.autoResizeToContent"))
                .checked(m.auto_fit)
                .on_click(move |checked, window, cx| {
                    af_cb(
                        "table.advancedProperties",
                        json!({ "tableId": tid, "autoFit": *checked }),
                        window,
                        cx,
                    );
                }),
        )
        .child(section_label(cat.translate("tableSidebar.alignment"), cx))
        .child(align_row)
        .into_any_element()
}

fn render_actions_and_footer_section(
    props: &TablePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let Some(m) = props.model else {
        return div().into_any_element();
    };
    let on_formula = Rc::clone(&props.on_open_dialog);
    let on_conv = Rc::clone(&props.on_open_dialog);
    let on_adv = Rc::clone(&props.on_open_dialog);
    let cb_hdr = Rc::clone(&props.on_pane_command);
    let row_id_opt = m.row_id;

    v_flex()
        .w_full()
        .gap_1p5()
        .when(props.show_advanced_tables, |col| {
            col.child(
                Button::new("tbl-sb-formula")
                    .small()
                    .outline()
                    .w_full()
                    .label(cat.translate("tableSidebar.addFormula"))
                    .on_click(move |_, window, cx| {
                        on_formula(ActiveDialog::TableFormula, window, cx);
                    }),
            )
            .child(
                Button::new("tbl-sb-convert")
                    .small()
                    .outline()
                    .w_full()
                    .label(cat.translate("tableSidebar.convertToText"))
                    .on_click(move |_, window, cx| {
                        on_conv(
                            ActiveDialog::ConvertTextTable {
                                table_to_text: true,
                            },
                            window,
                            cx,
                        );
                    }),
            )
        })
        .child(
            Checkbox::new("tbl-sb-repeat-hdr")
                .label(cat.translate("tableSidebar.repeatHeaderRow"))
                .checked(m.repeat_header_row)
                .on_click(move |checked, window, cx| {
                    let params = if let Some(rid) = row_id_opt {
                        json!({ "rowId": rid.0, "isHeader": *checked })
                    } else {
                        json!({ "isHeader": *checked })
                    };
                    cb_hdr("table.rowProperties", params, window, cx);
                }),
        )
        .child(
            h_flex().w_full().pt_2().justify_center().child(
                div()
                    .id("tbl-sb-show-adv")
                    .text_xs()
                    .text_color(cx.theme().primary)
                    .underline()
                    .cursor_pointer()
                    .child(cat.translate("tableSidebar.showAdvanced"))
                    .on_click(move |_, window, cx| {
                        on_adv(ActiveDialog::TableProperties, window, cx);
                    }),
            ),
        )
        .into_any_element()
}

/// Renders the scrollable body of [`ActivePanel::TableSettings`] (shared between docked and detached shells).
#[must_use]
pub fn render_table_settings_pane_body(props: &TablePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    if props.model.is_none() {
        return v_flex()
            .flex_1()
            .p_3()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("tableSidebar.noTableSelected")),
            )
            .into_any_element();
    }

    v_flex()
        .id("rocx-table-settings-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .p_3()
        .gap_2p5()
        .when(props.show_advanced_tables, |col| {
            col.child(render_look_section(props, cat, cx))
                .child(section_divider(props.tokens))
                .child(render_template_section(props, cat, cx))
                .child(section_divider(props.tokens))
        })
        .child(render_borders_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_rows_cols_actions_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_size_and_alignment_section(props, cat, cx))
        .child(section_divider(props.tokens))
        .child(render_actions_and_footer_section(props, cat, cx))
        .into_any_element()
}

/// Renders the contextual Table Settings side pane (`ActivePanel::TableSettings`).
#[must_use]
pub fn render_table_settings_pane(props: &TablePaneProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    let pane = v_flex()
        .id("rocx-table-settings-pane")
        .flex_none()
        .w(px(280.0))
        .h_full()
        .min_h_0();
    let border_edge = SidePaneLogicalDividerEdge::for_panel(ActivePanel::TableSettings)
        .unwrap_or(SidePaneLogicalDividerEdge::Start);
    let body = render_table_settings_pane_body(props, cx);

    border_edge
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("tableSidebar.title"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::json;

    use super::{TableSidebarModel, active_table_node_id};

    #[test]
    fn table_sidebar_model_hydrates_only_when_caret_is_inside_table() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(TableSidebarModel::from_session(&session).is_none());
        assert!(active_table_node_id(&session).is_none());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").unwrap(),
                json!({ "rows": 2, "cols": 3 }),
            ))
            .unwrap();
        let model = TableSidebarModel::from_session(&session).expect("caret inside new table");
        assert_eq!(active_table_node_id(&session), Some(model.table_id));
        assert_eq!(model.col_count, 3);
        assert!(model.auto_fit);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.advancedProperties").unwrap(),
                json!({
                    "tableId": model.table_id.0,
                    "autoFit": false,
                    "look": { "firstRow": true, "lastRow": true, "firstColumn": true, "noHBand": true },
                }),
            ))
            .unwrap();
        let updated = TableSidebarModel::from_session(&session).expect("updated table");
        assert!(!updated.auto_fit);
        assert!(updated.look.header_row);
        assert!(updated.look.total_row);
        assert!(updated.look.first_column);
        assert!(!updated.look.banded_rows);
    }
}
