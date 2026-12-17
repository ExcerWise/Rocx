use super::{Deserialize, Serialize, Value};

/// Paper source tray metadata reported by [`crate::DocxClient::list_printers`] (`print.listPrinters`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintTrayInfo {
    /// Platform tray identifier or name.
    pub id: String,
    /// Human-readable tray display label.
    pub display_name: String,
}

/// Discovered printer capability summary returned by [`crate::DocxClient::list_printers`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterInfo {
    /// Printer queue or virtual destination name.
    pub name: String,
    /// Whether this entry is the OS default printer.
    pub is_default: bool,
    /// Whether the printer supports duplex printing.
    pub supports_duplex: bool,
    /// Whether the printer supports color output.
    pub supports_color: bool,
    /// Discovered paper trays supported by this printer.
    pub trays: Vec<PrintTrayInfo>,
}

/// Request parameters for [`crate::DocxClient::plan_print_job`] (`print.planJob`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobPlanParams {
    /// Target printer queue name, or `None` for the default destination.
    pub printer_name: Option<String>,
    /// Optional paper tray identifier.
    pub tray: Option<String>,
    /// Duplex mode (`"simplex"`, `"longEdge"`, or `"shortEdge"`).
    pub duplex: Option<String>,
    /// Color mode (`"color"`, `"grayscale"`, or `"blackTextOnly"`).
    pub color_mode: Option<String>,
    /// Comments mode (`"none"`, `"inMargins"`, or `"endOfDocument"`).
    pub comments_mode: Option<String>,
    /// Page range specification (for example `"1-3,5"`).
    pub range_spec: Option<String>,
    /// Page parity filter (`"all"`, `"oddOnly"`, or `"evenOnly"`).
    pub parity: Option<String>,
    /// Number of copies (`1..=999`).
    pub copies: Option<u32>,
    /// Whether multi-copy output is collated.
    pub collate: Option<bool>,
    /// Sheet imposition specification (preset name or structured JSON object).
    pub imposition: Option<Value>,
}

/// Validated print job plan returned by [`crate::DocxClient::plan_print_job`] (`print.planJob`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobPlanResult {
    /// Whether the planned job configuration is valid.
    pub valid: bool,
    /// Total number of pages in the active document layout.
    pub total_document_pages: usize,
    /// Ordered 1-based page numbers scheduled for printing.
    pub planned_pages: Vec<usize>,
    /// Total count of logical document pages scheduled (`planned_pages.len()`).
    pub planned_page_count: usize,
    /// Number of physical output sheets required after imposition.
    pub sheet_count: usize,
    /// Resolved target printer name, if specified.
    pub printer_name: Option<String>,
    /// Resolved paper tray identifier, if specified.
    pub tray: Option<String>,
    /// Resolved duplex mode identifier.
    pub duplex: String,
    /// Resolved color mode identifier.
    pub color_mode: String,
    /// Resolved comments mode identifier.
    pub comments_mode: String,
    /// Resolved page range specification string, if specified.
    pub range_spec: Option<String>,
    /// Resolved parity filter identifier.
    pub parity: String,
    /// Copy count for the print job.
    pub copies: u32,
    /// Whether copies are collated.
    pub collate: bool,
    /// Resolved imposition mode label.
    pub imposition: String,
}
