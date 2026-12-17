//! MS Word table grid solver, horizontal/vertical cell merging, conditional table
//! style resolution, weighted border conflict precedence, and multi-page row pagination.

use std::collections::BTreeMap;

use rocx_contracts::{HyphenationSettings, NodeId};
use rocx_fonts::TextMeasurer;
use rocx_proof::HyphenatorRegistry;
use rocx_store::OoxmlPackage;

use crate::cascade::StyleCascade;
use crate::compat::CompatibilityProfile;
use crate::fields::{FieldSettlementState, PackageMetadata};
use crate::line_break::{LayoutOptions, ProofChunkSpec, SectionSpec, StyleCatalogMeta};
use crate::notes::ResolvedNoteMarks;
use crate::numbering::NumberingResolver;
use crate::theme::ThemeCatalog;
use crate::walker::{MarkupCatalog, ParaCommentSpan, StoryTable};

const MAX_TABLE_COLS: usize = 63;
const MAX_TABLE_ROWS: usize = 16_384;
const MAX_TABLE_CELLS: usize = 65_536;
const MIN_COLUMN_PT: f64 = 1.0;

pub(super) fn ordered_pair(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Shared pass-level services threaded from `line_break::run_layout_pass` into table preparation.
pub(crate) struct TablePassServices<'a> {
    pub(crate) pkg: &'a OoxmlPackage,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) cascade: &'a StyleCascade,
    pub(crate) metadata: &'a PackageMetadata,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) options: &'a LayoutOptions<'a>,
    pub(crate) markup_catalog: &'a MarkupCatalog,
    pub(crate) style_meta: &'a StyleCatalogMeta,
    pub(crate) theme: &'a ThemeCatalog,
    pub(crate) bibliography: &'a rocx_store::BibliographyStore,
    pub(crate) hyphenation: HyphenationSettings,
    pub(crate) hyphenators: &'a HyphenatorRegistry,
    pub(crate) package_byte_size: Option<u64>,
    pub(crate) prev_settlement: &'a FieldSettlementState,
    pub(crate) note_marks: Option<&'a ResolvedNoteMarks>,
    pub(crate) active_note_id: Option<(bool, i32)>,
    pub(crate) is_pass_two: bool,
    pub(crate) section_index: usize,
    pub(crate) section_spec: &'a SectionSpec,
    pub(crate) numbering: &'a mut NumberingResolver,
    pub(crate) seq_counters: &'a mut BTreeMap<String, u32>,
    pub(crate) field_runtime: &'a mut crate::fields::FieldEvalRuntime,
    pub(crate) proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

pub(crate) use grid::collect_table_cells_with_scope_for_scan;
pub(crate) use row_pagination::{
    PreparedTable, paginate_table_across_pages, prepare_table_for_pass,
};

mod grid;

mod cell_style;

mod borders;

mod row_pagination;

#[cfg(test)]
mod tests;
