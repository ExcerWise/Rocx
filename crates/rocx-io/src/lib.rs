#![forbid(unsafe_code)]

//! Layer 3 document import/export codecs and the pluggable format registry.

pub mod cancel;
pub mod doc;
pub mod epub;
pub mod error;
pub mod html;
pub mod hwpx;
pub mod limits;
pub mod loss;
pub mod markdown_export;
pub mod markdown_import;
pub mod odt;
pub mod ooxml;
pub mod pdf_export;
pub mod pdf_import;
pub mod registry;
pub mod rtf;
pub(crate) mod shared;
pub mod txt;
pub mod wpd;

pub use cancel::CancellationToken;
pub use doc::{DocImporter, import_doc_to_package};
pub use epub::{EpubCodec, export_document_to_epub, import_epub_to_package};
pub use error::IoError;
pub use html::{HtmlCodec, export_document_to_html, import_html_to_package};
pub use hwpx::{
    HwpxCodec, HwpxLossCategory, HwpxSaveInspection, export_document_to_hwpx,
    import_hwpx_to_package, inspect_hwpx_save_loss,
};
pub use limits::{
    MAX_DOC_BYTES, MAX_DOC_DIR_ENTRIES, MAX_DOC_IMAGES, MAX_DOC_PIECES, MAX_DOC_SECTORS,
    MAX_DOC_STYLES, MAX_DOC_TABLE_COLS, MAX_DOC_TABLE_ROWS, MAX_EPUB_BYTES, MAX_EPUB_CHAPTERS,
    MAX_FODT_BYTES, MAX_HTML_BYTES, MAX_HTML_NODES, MAX_HWPX_BYTES, MAX_HWPX_IMAGES,
    MAX_HWPX_NESTING_DEPTH, MAX_HWPX_SECTIONS, MAX_HWPX_STYLES, MAX_HWPX_TABLE_COLS,
    MAX_HWPX_TABLE_ROWS, MAX_RTF_BYTES, MAX_RTF_DESTINATIONS, MAX_RTF_NESTING_DEPTH, MAX_TXT_BYTES,
    MAX_WPD_BYTES, MAX_WPD_DEPTH, MAX_WPD_PACKETS, MAX_WPD_TABLE_COLS, MAX_WPD_TABLE_ROWS,
};
pub use loss::{ExportLossReport, inspect_format_export_loss};
pub use markdown_export::{
    MarkdownExportOptions, MarkdownExportOutput, MarkdownExporter, MarkdownLossCategory,
    MarkdownPage, MarkdownSaveInspection, export_document_to_markdown, inspect_markdown_save_loss,
};
pub use markdown_import::{MarkdownImporter, import_markdown_to_package};
pub use odt::{
    FodtCodec, OdtCodec, OdtLossCategory, OdtSaveInspection, export_document_to_fodt,
    export_document_to_odt, import_fodt_to_package, import_odt_to_package, inspect_odt_save_loss,
};
pub use ooxml::{DocmCodec, DocxCodec, DotmCodec, DotxCodec};
pub use pdf_export::{
    FlattenedPageBitmap, PdfComplianceProfile, PdfExportOptions, PdfExporter,
    export_display_lists_to_pdf, export_document_to_pdf, export_document_to_pdf_with_diagnostics,
    export_flattened_redacted_pdf,
};
pub use pdf_import::{PdfImporter, import_pdf_to_docx};
pub use registry::{
    CodecCapabilities, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, ExportedMedia, FormatId, FormatRegistry, ImportOptions, ImportResult,
    OoxmlExportConformance, SecretCredential, SecurityProviders, TemplateOpenMode,
};
pub use rtf::{RtfCodec, export_document_to_rtf, import_rtf_to_package};
pub use txt::{PlainTextCodec, export_document_to_plain_text, import_plain_text_to_package};
pub use wpd::{WpdImporter, import_wpd_to_package};
