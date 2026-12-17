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

mod section;
pub use self::section::{
    active_table_node_id, render_table_settings_pane, render_table_settings_pane_body,
};
use self::section::{find_enclosing_table_for_para, parse_tbl_look_model, resolve_col_index};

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

#[cfg(test)]
mod tests;
