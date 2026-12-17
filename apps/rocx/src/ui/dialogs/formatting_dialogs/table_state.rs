use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableBorderScope {
    #[default]
    Keep,
    All,
    Outside,
    None,
}

/// Active category tab inside [`crate::state::ActiveDialog::TableProperties`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableAdvancedTab {
    #[default]
    Table,
    Row,
    Column,
    Cell,
    BordersAndBackground,
    TablePosition,
    TextWrapping,
    AlternativeText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePropertiesDialogState {
    pub has_table: bool,
    pub table_id: Option<u64>,
    pub table_alignment: String,
    pub table_width_pt_text: String,
    pub column_widths_pt_text: String,
    pub initial_column_widths_twips: Vec<i32>,
    pub column_count: usize,
    pub header_row_repeat: bool,
    pub cell_valign: String,
    pub cell_fill_hex: String,
    pub border_scope: TableBorderScope,
    pub border_style: String,
    pub border_color_hex: String,
    pub border_width_eighths: u32,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
    pub active_tab: TableAdvancedTab,
    pub table_width_enabled: bool,
    pub table_width_unit: String,
    pub table_indent_pt_text: String,
    pub auto_fit: bool,
    pub def_mar_top_text: String,
    pub def_mar_left_text: String,
    pub def_mar_bottom_text: String,
    pub def_mar_right_text: String,
    pub cell_spacing_enabled: bool,
    pub cell_spacing_text: String,
    pub advanced_table_dirty: bool,
    pub row_ids: Vec<u64>,
    pub selected_row_index: usize,
    pub row_height_enabled: bool,
    pub row_height_text: String,
    pub row_height_rule: String,
    pub row_allow_break: bool,
    pub row_alignment: String,
    pub row_h_align: String,
    pub row_v_align: String,
    pub row_dirty: bool,
    pub selected_col_index: usize,
    pub col_width_enabled: bool,
    pub col_width_text: String,
    pub col_width_unit: String,
    pub col_h_align: String,
    pub col_v_align: String,
    pub col_dirty: bool,
    pub cell_width_enabled: bool,
    pub cell_width_text: String,
    pub cell_width_unit: String,
    pub cell_use_default_margins: bool,
    pub cell_mar_top_text: String,
    pub cell_mar_left_text: String,
    pub cell_mar_bottom_text: String,
    pub cell_mar_right_text: String,
    pub cell_wrap_text: bool,
    pub cell_h_align: String,
    pub cell_dirty: bool,
    pub wrap_around: bool,
    pub pos_horz_anchor: String,
    pub pos_vert_anchor: String,
    pub pos_x_text: String,
    pub pos_y_text: String,
    pub pos_dist_top_text: String,
    pub pos_dist_left_text: String,
    pub pos_dist_bottom_text: String,
    pub pos_dist_right_text: String,
    pub pos_allow_overlap: bool,
    pub alt_title: String,
    pub alt_description: String,
}

impl Default for TablePropertiesDialogState {
    fn default() -> Self {
        Self {
            has_table: false,
            table_id: None,
            table_alignment: "left".to_owned(),
            table_width_pt_text: "16.51 cm".to_owned(),
            column_widths_pt_text: String::new(),
            initial_column_widths_twips: Vec::new(),
            column_count: 0,
            header_row_repeat: false,
            cell_valign: "top".to_owned(),
            cell_fill_hex: "clear".to_owned(),
            border_scope: TableBorderScope::Keep,
            border_style: "single".to_owned(),
            border_color_hex: "000000".to_owned(),
            border_width_eighths: 4,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
            active_tab: TableAdvancedTab::Table,
            table_width_enabled: true,
            table_width_unit: "dxa".to_owned(),
            table_indent_pt_text: "0 cm".to_owned(),
            auto_fit: true,
            def_mar_top_text: "0 cm".to_owned(),
            def_mar_left_text: "0.19 cm".to_owned(),
            def_mar_bottom_text: "0 cm".to_owned(),
            def_mar_right_text: "0.19 cm".to_owned(),
            cell_spacing_enabled: false,
            cell_spacing_text: "0 cm".to_owned(),
            advanced_table_dirty: false,
            row_ids: Vec::new(),
            selected_row_index: 0,
            row_height_enabled: false,
            row_height_text: "0.5 cm".to_owned(),
            row_height_rule: "atLeast".to_owned(),
            row_allow_break: true,
            row_alignment: "left".to_owned(),
            row_h_align: "left".to_owned(),
            row_v_align: "top".to_owned(),
            row_dirty: false,
            selected_col_index: 0,
            col_width_enabled: true,
            col_width_text: "3 cm".to_owned(),
            col_width_unit: "dxa".to_owned(),
            col_h_align: "left".to_owned(),
            col_v_align: "top".to_owned(),
            col_dirty: false,
            cell_width_enabled: false,
            cell_width_text: "3 cm".to_owned(),
            cell_width_unit: "dxa".to_owned(),
            cell_use_default_margins: true,
            cell_mar_top_text: "0 cm".to_owned(),
            cell_mar_left_text: "0.19 cm".to_owned(),
            cell_mar_bottom_text: "0 cm".to_owned(),
            cell_mar_right_text: "0.19 cm".to_owned(),
            cell_wrap_text: true,
            cell_h_align: "left".to_owned(),
            cell_dirty: false,
            wrap_around: false,
            pos_horz_anchor: "margin".to_owned(),
            pos_vert_anchor: "text".to_owned(),
            pos_x_text: "0 cm".to_owned(),
            pos_y_text: "0 cm".to_owned(),
            pos_dist_top_text: "0 cm".to_owned(),
            pos_dist_left_text: "0.32 cm".to_owned(),
            pos_dist_bottom_text: "0 cm".to_owned(),
            pos_dist_right_text: "0.32 cm".to_owned(),
            pos_allow_overlap: true,
            alt_title: String::new(),
            alt_description: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitCellDialogState {
    pub rows_text: String,
    pub cols_text: String,
    pub validation_error: Option<String>,
}

impl Default for SplitCellDialogState {
    fn default() -> Self {
        Self {
            rows_text: "1".to_owned(),
            cols_text: "2".to_owned(),
            validation_error: None,
        }
    }
}

impl SplitCellDialogState {
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let rows = parse_bounded_usize(&self.rows_text, 1, 64, cat)?;
        let cols = parse_bounded_usize(&self.cols_text, 1, 32, cat)?;
        Ok(cmd_req(
            "table.splitCell",
            json!({ "rows": rows, "cols": cols }),
        ))
    }
}
