//! Monolithic-to-Master document conversion assessment, split planning, and path derivation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use rocx_contracts::{NodeId, PartId};
use rocx_layout::{BlockBox, CompatibilityProfile, DocumentLayout, StyleCascade, ThemeCatalog};
use rocx_store::{
    MAX_MASTER_SUBDOCS, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, encode_subdoc_target_uri,
    package_has_subdocs, project_final_paragraph_text, read_app_properties_summary,
};
use serde::{Deserialize, Serialize};

use super::outline::{
    body_movable_len, build_style_heading_fallbacks, find_body_element,
    resolve_paragraph_outline_level,
};
use super::structure::{is_reserved_dos_stem, sanitize_subdoc_filename_stem};
use crate::error::CommandError;

const MAX_DESCENDANT_DEPTH: usize = 32;
const MAX_SPLIT_TITLE_CHARS: usize = 80;
const TITLE_LOOKAHEAD_BLOCKS: usize = 5;
const DEFAULT_PAGE_INTERVAL: usize = 15;
const FALLBACK_BLOCKS_PER_PAGE: usize = 35;
const MIN_OFFER_PAGES: usize = 20;
const MIN_OFFER_PAGES_WITH_NAV: usize = 12;

/// Strategy used to partition a monolithic document into subdocuments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplitStrategy {
    /// Split at level-1 headings (e.g. `Heading1`, `Appendix1`).
    Heading1,
    /// Split at level-1 and level-2 headings.
    Heading2,
    /// Split at level-1, level-2, and level-3 headings.
    Heading3,
    /// Split at explicit Word section boundaries (`<w:pPr><w:sectPr>`).
    Sections,
    /// Split roughly every `N` rendered pages on a new block boundary.
    PageInterval(usize),
    /// Caller-supplied custom block start indices.
    Custom,
}

/// Output directory organization for the generated master and subdocument `.docx` files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MasterFolderLayout {
    /// Place master document and all subdocuments directly inside `target_dir`.
    SameFolder,
    /// Place master document and all subdocuments together inside `target_dir/<subfolder>`.
    AllInSubfolder,
    /// Place master document inside `target_dir` and subdocuments inside `target_dir/<subfolder>`.
    SubdocsInSubfolder,
}

/// Mapping of a single laid-out page to the first new top-level body block starting on that page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageBlockInfo {
    /// Zero-based sequential page index in `layout.pages`.
    pub page_index: usize,
    /// One-based display page number shown on the page.
    pub display_page_number: u32,
    /// Index into `w:body` movable blocks for the first block that did not appear on earlier pages.
    pub first_new_block_idx: Option<usize>,
    /// `true` when every body block on this page continued from an earlier page.
    pub is_continuation_only: bool,
    /// Heading title on this page (from the first new heading block), if any.
    pub heading_title: Option<String>,
    /// Outline level (`1..=9`) of [`Self::heading_title`], if any.
    pub heading_level: Option<u8>,
}

/// Planned subdocument split boundary anchored at a top-level `w:body` block index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedSplit {
    /// Inclusive starting index into `w:body` movable blocks.
    pub start_block_idx: usize,
    /// Zero-based page index where `start_block_idx` first appears.
    pub page_index: usize,
    /// Clean display title extracted at or near `start_block_idx`.
    pub heading_title: String,
    /// Effective outline level (`1..=9`) of `start_block_idx`, if it is a heading.
    pub heading_level: Option<u8>,
}

/// Assessment of whether a monolithic document should be offered master-document conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterConversionAssessment {
    /// `true` when heuristics recommend offering master conversion to the user.
    pub should_offer: bool,
    /// Total laid-out page count.
    pub page_count: usize,
    /// Counts of level-1, level-2, and level-3 headings in `w:body`.
    pub heading_counts: [usize; 3],
    /// Total section count across layout and body XML.
    pub section_count: usize,
    /// `true` when TOC entries or TOC fields/SDTs are present.
    pub has_toc: bool,
    /// `true` when index entries or `XE`/`INDEX` fields are present.
    pub has_index: bool,
    /// Recommended default [`SplitStrategy`].
    pub recommended_strategy: SplitStrategy,
    /// Precomputed splits for [`Self::recommended_strategy`].
    pub suggested_splits: Vec<SuggestedSplit>,
    /// Default value for keeping leading blocks before the first split in the master document.
    pub keep_preamble_default: bool,
}

/// Resolved filesystem path and `<w:subDoc>` URI for one generated subdocument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedSubdocPath {
    /// Sanitized, deduplicated `.docx` filename.
    pub file_name: String,
    /// Full destination path on disk.
    pub full_path: PathBuf,
    /// Encoded `<w:subDoc>` target URI relative to the master document.
    pub relative_uri: String,
}

/// Complete planned output paths for master-document conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedConversionPaths {
    /// Full path of the generated master `.docx` file.
    pub master_path: PathBuf,
    /// Directory where subdocuments will be written.
    pub subdoc_dir: PathBuf,
    /// Directory where the master `.docx` will be written.
    pub master_dir: PathBuf,
    /// Ordered subdocument path descriptors matching the split segments.
    pub subdocs: Vec<PlannedSubdocPath>,
}

struct BodyBlockIndex<'a> {
    movable_blocks: Vec<&'a OoxmlElement>,
    block_outline_levels: Vec<Option<u8>>,
    block_first_page: Vec<Option<usize>>,
    page_infos: Vec<PageBlockInfo>,
    heading_counts: [usize; 3],
    xml_section_count: usize,
    section_starts: Vec<usize>,
    has_toc_xml: bool,
    has_index_xml: bool,
    estimated_page_count: usize,
    block_est_pages: Vec<usize>,
}

mod index_body_optional;
pub use self::index_body_optional::build_page_block_index;
pub(crate) use self::index_body_optional::extract_segment_headings_for_blocks;
use self::index_body_optional::{compute_splits_from_index, index_body_and_optional_pages};

mod derive_master_conversion;

pub use self::derive_master_conversion::{
    assess_document_for_master_conversion, assess_document_for_master_conversion_opt,
    compute_splits_for_strategy, compute_splits_for_strategy_opt, derive_master_conversion_paths,
    derive_master_conversion_paths_with_overrides,
};

#[cfg(test)]
mod tests;
