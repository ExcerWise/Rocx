//! CSL 1.0.2 style registry, `hayagriva` formatter, built-in fallback, and HTML run parser.

mod fallback;
mod formatter;
mod hayagriva_entry;
mod html_runs;
mod registry;

pub use self::formatter::{CslDocumentFormatOutput, format_document_citations};
pub use self::html_runs::{parse_html_bib_paragraphs, parse_html_styled_runs, runs_to_plain_text};
#[cfg(test)]
pub(crate) use self::registry::validate_csl_xml_bounds;
pub use self::registry::{
    CslStyleDescriptor, CslStyleRegistry, CslStyleSource, ResolvedCslStyle,
    default_zotero_data_dir, style_id_to_slug,
};
