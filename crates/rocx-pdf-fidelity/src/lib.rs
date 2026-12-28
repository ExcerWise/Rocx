#![forbid(unsafe_code)]

//! Standalone PDF fidelity, trait audit, DOCX interop, and sandbox stress harness.

pub mod args;
pub mod baseline;
pub mod discovery;
pub mod pipeline;
pub mod report;
pub mod runner;
pub mod text_metrics;
pub mod traits;

pub use args::{PDF_FIDELITY_HELP, PdfFidelityOptions, PdfTestMode, parse_pdf_fidelity_args};
pub use baseline::{
    PdfBaselineEntry, PdfBaselineFile, PdfCaseResult, PdfCaseVerdict, PdfThresholds,
};
pub use discovery::{DiscoveredPdf, SizeBucket, discover_pdfs};
pub use pipeline::{ImportBackend, PdfSandboxOutcome};
pub use report::{PdfFidelityReport, write_pdf_reports};
pub use runner::{run_pdf_fidelity, run_pdf_fidelity_cli};
pub use text_metrics::{FirstImportTextComparison, TextRoundtripComparison};
pub use traits::{PdfTraits, classify_pdf_traits};
