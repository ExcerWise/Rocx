#![forbid(unsafe_code)]

//! Layer 3 bounded print page-range engine, hardened `krilla` PDF builder,
//! and native OS print adapter.

use thiserror::Error;

pub mod color;
pub mod comments;
pub mod imposition;
pub mod pdf;
pub mod platform;
pub mod printer;
pub mod range;

pub use color::apply_print_color_mode;
pub use comments::{PrintableCommentItem, apply_print_comments_mode};
pub use imposition::{
    BookletBinding, BookletSheetPair, ImpositionMode, MAX_IMPOSED_SLOTS, MAX_PRINT_COMMANDS,
    MAX_PRINT_PRIMITIVES, MAX_SHEET_COMMANDS, MAX_SHEET_DIMENSION_PT, MAX_SHEET_PRIMITIVES,
    MIN_SHEET_DIMENSION_PT, NUpCount, NUpOrder, SheetSize, booklet_sheet_pairs,
    impose_display_lists,
};
pub use pdf::{
    build_print_pdf, build_print_pdf_with_comments, render_display_lists_to_pdf,
    render_display_lists_to_pdf_with_fonts,
};
pub use platform::{
    sanitize_job_title, stage_print_pdf, submit_pdf_to_os_print,
    submit_pdf_to_os_print_with_options,
};
pub use printer::{
    OsPrinterDiscovery, PaperTrayInfo, PrinterCapabilityInfo, PrinterDiscoveryProvider,
    validate_printer_identifier,
};
pub use range::{
    MAX_COPIES, MAX_PRINT_PAGES, MAX_SPEC_CHARS, PrintJobConfig, PrintParity, PrintPipelineConfig,
    build_print_plan, parse_page_range, resolve_effective_tray, resolve_page_tray_hints,
};

/// Errors returned by print planning, PDF generation, and OS print submission.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PrintError {
    /// Page range specification was malformed, empty, or out of bounds.
    #[error("invalid print page range: {0}")]
    InvalidRange(String),
    /// Requested total printed pages exceeded [`MAX_PRINT_PAGES`].
    #[error("print job page count {0} exceeds maximum ({MAX_PRINT_PAGES})")]
    TooManyPages(usize),
    /// Requested copy count exceeded [`MAX_COPIES`].
    #[error("print copy count {0} exceeds maximum ({MAX_COPIES})")]
    TooManyCopies(u32),
    /// Imposition configuration, sheet size, or source page geometry was invalid.
    #[error("invalid print imposition: {0}")]
    InvalidImposition(String),
    /// Building or serializing the vector PDF failed.
    #[error("failed to build print PDF: {0}")]
    PdfBuild(String),
    /// Staging or submitting the PDF to the native OS print pipeline failed.
    #[error("failed to submit print job to OS: {0}")]
    PlatformPrint(String),
}
