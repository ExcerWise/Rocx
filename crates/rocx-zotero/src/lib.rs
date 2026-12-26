#![forbid(unsafe_code)]

//! Layer 3 direct Zotero Reference Manager client and CSL 1.0.2 citation formatter.

pub mod client;
pub mod csl;
pub mod csl_json;
pub mod error;
pub mod transport;

pub use client::{ZoteroClient, ZoteroLibraryScope, ZoteroSearchQuery};
pub use csl::{
    CslDocumentFormatOutput, CslStyleDescriptor, CslStyleRegistry, CslStyleSource,
    ResolvedCslStyle, default_zotero_data_dir, format_document_citations,
    parse_html_bib_paragraphs, parse_html_styled_runs, runs_to_plain_text, style_id_to_slug,
};
pub use csl_json::{
    csl_json_to_bib_source, extract_csl_year, format_csl_creators_display, parse_csljson_map,
    parse_zotero_collections, parse_zotero_groups, parse_zotero_items_response,
    zotero_data_to_csl_json,
};
pub use error::ZoteroError;
pub use transport::{
    UreqZoteroTransport, ZoteroHttpRequest, ZoteroHttpResponse, ZoteroTransport,
    normalize_local_base, validate_request_target,
};

#[cfg(test)]
mod tests;
