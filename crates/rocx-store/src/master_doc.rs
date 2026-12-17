//! Master document (`<w:subDoc>`) inspection, validation, and deterministic multi-file book assembly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use rocx_contracts::{EngineError, NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::bibliography::{
    BibSource, BibliographyStore, MAX_BIB_SOURCES, read_bibliography_from_package,
    write_bibliography_to_package_with_parts,
};
use crate::errors::{PackageInvariantCode, StoreError, StoreRejection};
use crate::namespaces::{BIB_NS, XmlNamespace};
use crate::opc::relationships::{REL_TYPE_CHART, REL_TYPE_DIAGRAM_DRAWING};
use crate::opc::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE,
    CONTENT_TYPE_COMMENTS_IDS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_EXTENDED_PROPERTIES,
    CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, CONTENT_TYPE_PEOPLE, CONTENT_TYPE_SETTINGS,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_DIAGRAM_COLORS,
    REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE,
    REL_TYPE_ENDNOTES, REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, REL_TYPE_PEOPLE, REL_TYPE_SETTINGS,
    REL_TYPE_SUBDOCUMENT, REL_TYPE_THEME, TargetMode, is_payload_relationship_type,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::WmlBuilder;
use crate::ops::lifecycle::{
    LifecycleSummary, allocate_positive_note_id, ensure_notes_part_with_separators,
    insert_abstract_and_num_in_order, next_unused_wml_id, resolve_notes_part_id,
};
use crate::ops::section::{body_sect_pr, find_body, upsert_sect_child};
use crate::ops::{replace_element_in_part, validate_ncname};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, add_relationship_preserving_id, ensure_numbering_part, ensure_part,
    ensure_raw_part, remove_part, remove_relationship, validate_package_invariants,
};
use crate::serialize::serialize_ooxml_part;
use crate::store::{NoteKind, StoryScope};
use crate::styles::model::styles_part;
use crate::styles::ops::import_styles_from_template;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// Maximum number of `<w:subDoc>` chapters admitted in a single master document.
pub const MAX_MASTER_SUBDOCS: usize = 64;

/// Maximum aggregate expanded payload across master + subdocuments (`64 MiB`).
pub const MAX_MASTER_AGGREGATE_BYTES: usize = 64 * 1024 * 1024;

/// Maximum UTF-8 byte length permitted for a `<w:subDoc>` external target path.
pub const MAX_SUBDOC_TARGET_LEN: usize = 1_024;

const MAX_WALK_DEPTH: usize = 32;
const MAX_BOOKMARK_NAME_LEN: usize = 40;
const MAX_BIB_TAG_LEN: usize = 64;
const MAX_COMMENT_THREAD_DEPTH: usize = 256;
const MAX_COMMENT_THREAD_ITERS: usize = 10_000;

const REL_TYPE_FONT_TABLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
const CONTENT_TYPE_FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
const REL_TYPE_WEB_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/webSettings";
const CONTENT_TYPE_WEB_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml";

/// One linked `<w:subDoc>` entry resolved from `word/document.xml` and its `.rels` part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterSubDocEntry {
    /// Authored OPC relationship identifier (`r:id`).
    pub rel_id: String,
    /// Verbatim `External` relationship `Target` string (never auto-fetched).
    pub target_path: String,
    /// Canonical `NodeId` of the `<w:subDoc>` element inside `w:body`.
    pub node_id: NodeId,
    /// Zero-based document order index among `<w:subDoc>` entries.
    pub order: usize,
}

/// Span metadata mapping an expanded chapter in `w:body` back to its `<w:subDoc>` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedSubdocProjection {
    /// Authored OPC relationship identifier (`r:id`) of the `<w:subDoc>` entry.
    pub rel_id: String,
    /// Verbatim `External` relationship `Target` string.
    pub target_path: String,
    /// Canonical `NodeId`s of the expanded body blocks belonging to this chapter.
    pub block_ids: Vec<NodeId>,
    /// Optional `NodeId` of the leading section-break paragraph inserted before this chapter.
    pub leading_break_id: Option<NodeId>,
    /// Optional `NodeId` of the trailing section-break paragraph inserted after this chapter.
    pub trailing_break_id: Option<NodeId>,
}

/// Block-index range and target URI specifying one subdocument split in [`build_master_document_from_splits`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterSplitSpec {
    /// Inclusive starting body block index in the source package.
    pub start_block_idx: usize,
    /// Exclusive ending body block index in the source package.
    pub end_block_idx: usize,
    /// Validated `<w:subDoc>` target path or URI (e.g., `"chapters/ch1.docx"`).
    pub target_uri: String,
}

/// Extracted standalone subdocument package produced by [`build_master_document_from_splits`].
#[derive(Debug, Clone)]
pub struct ConvertedSubDocument {
    /// Validated `<w:subDoc>` target path or URI matching the input [`MasterSplitSpec`].
    pub target_uri: String,
    /// Inclusive starting body block index in the source package.
    pub start_block_idx: usize,
    /// Exclusive ending body block index in the source package.
    pub end_block_idx: usize,
    /// Standalone subdocument OOXML package.
    pub package: OoxmlPackage,
}

/// Complete master document and extracted subdocument packages produced by [`build_master_document_from_splits`].
#[derive(Debug, Clone)]
pub struct ConvertedMasterBundle {
    /// Resulting master document package containing `<w:subDoc>` links and optional preamble.
    pub master_package: OoxmlPackage,
    /// Extracted subdocument packages in split order.
    pub subdocuments: Vec<ConvertedSubDocument>,
    /// Number of leading body blocks retained in `master_package` as preamble.
    pub preamble_block_count: usize,
}

mod reorder_subdocuments;
pub(crate) use self::reorder_subdocuments::{
    apply_insert_subdocument, apply_remove_subdocument, apply_reorder_subdocuments,
};
use self::reorder_subdocuments::{
    body_has_r_conflict, ensure_part_rels_binding, is_subdoc_elem, make_subdoc_element,
    map_rej_to_store_err, map_store_err, para_has_non_ppr_content, push_unique_part,
};
pub use self::reorder_subdocuments::{
    decode_subdoc_target_to_path, encode_subdoc_target_uri, list_master_subdocs,
    package_expanded_bytes, package_has_subdocs, validate_subdoc_target_path,
};

mod replace_subdocument_blocks;
pub(crate) use self::replace_subdocument_blocks::apply_replace_subdocument_with_blocks;
pub use self::replace_subdocument_blocks::{
    assemble_master_document, merge_subdocs_into_master_with_spans,
};
use self::replace_subdocument_blocks::{is_non_empty_body_block, node_ends_with_sect_pr};

mod copy_nested_part;
use self::copy_nested_part::{
    adapt_element_fresh, attach_missing_bindings, build_body_trailing_sect,
    build_next_page_sect_paragraph, clone_sect_children, collect_subdoc_bookmarks,
    copy_nested_part_graph, copy_owner_relationships, copy_payload_relationship,
    gc_unreferenced_main_hf_parts, is_diagram_or_chart_rel_type, is_part_targeted,
    merge_root_bindings, merge_single_subdoc, merge_subdoc_root_bindings, part_name_exists,
    rel_target_from_owner, truncate_with_suffix,
};

mod merge_subdoc_comments;
use self::merge_subdoc_comments::{
    ensure_comments_target_part, ensure_main_rel_to_part, ensure_owner_rel_to_part,
    insert_abstract_only, merge_subdoc_bibliography, merge_subdoc_comments, merge_subdoc_notes,
    merge_subdoc_numbering, merge_subdoc_styles, resolve_main_related_part_id,
    resolve_numbering_part_id,
};

mod field;
pub use self::field::collapse_expanded_master_package;
use self::field::{
    adapt_existing_elem_wml_attr, collect_elem_text, field_switch_takes_arg, next_field_token,
    remap_cloned_element,
};

mod merge_subdoc_packages;
pub use self::merge_subdoc_packages::merge_subdoc_packages;
use self::merge_subdoc_packages::{
    attr_upper_by_local, clean_cloned_base_subdoc, collect_elem_para_ids,
    collect_extracted_refs_from_elem, collect_style_num_ids, copy_selected_owner_relationships,
    copy_theme_from_master, extract_hf_parts_from_master, extract_notes_from_master,
};

mod comments_master;
use self::comments_master::{
    balance_split_review_ranges, extract_comments_from_master, extract_numbering_from_master,
    strip_nested_subdocs_from_elem,
};

mod block_slice_subdocument;
pub use self::block_slice_subdocument::{
    build_master_document_from_splits, extract_blocks_to_subdocument_package,
};

enum RawParaSplitPiece {
    Runs(Vec<OoxmlNode>),
    Subdoc(NodeId),
}

enum HoistedParaPiece {
    Paragraph(Arc<OoxmlElement>),
    Subdoc(NodeId),
}

struct ReplaceSubdocsCtx<'a> {
    replacements: &'a BTreeMap<NodeId, MergedSubdocBlocks>,
    entry_meta: &'a BTreeMap<NodeId, (&'a str, &'a str)>,
    spans_out: &'a mut BTreeMap<NodeId, ExpandedSubdocProjection>,
    insert_breaks: bool,
    trailing_sect: Option<&'a OoxmlElement>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
}

struct SubdocSlotCtx<'a> {
    insert_breaks: bool,
    master_trailing_sect: Option<&'a OoxmlElement>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
}

struct SubdocSlotOutcome {
    created_ids: Vec<NodeId>,
    block_ids: Vec<NodeId>,
    leading_break_id: Option<NodeId>,
    trailing_break_id: Option<NodeId>,
    body_trailing_sect: Option<Arc<OoxmlElement>>,
    skip_next_empty_sect: bool,
}

struct BookmarkAllocator {
    used_ids: BTreeSet<i64>,
    next_id: i64,
    used_names: BTreeSet<String>,
}

impl BookmarkAllocator {
    fn from_package(pkg: &OoxmlPackage) -> Self {
        let mut alloc = Self {
            used_ids: BTreeSet::new(),
            next_id: 1,
            used_names: BTreeSet::new(),
        };
        for part in pkg.parts().values() {
            alloc.scan_elem(&part.root, 0);
        }
        alloc
    }

    fn scan_elem(&mut self, elem: &OoxmlElement, depth: usize) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        if elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart") {
            if let Some(id) = elem
                .wml_attr("id")
                .and_then(|v| parse_i64_bytes(v.as_bytes()))
            {
                self.used_ids.insert(id);
                if id >= self.next_id {
                    self.next_id = id.saturating_add(1);
                }
            }
            if let Some(name) = elem.wml_attr("name") {
                self.used_names.insert(name.to_ascii_lowercase());
            }
        } else if (elem.kind == NodeKind::BookmarkEnd || elem.is_wml("bookmarkEnd"))
            && let Some(id) = elem
                .wml_attr("id")
                .and_then(|v| parse_i64_bytes(v.as_bytes()))
        {
            self.used_ids.insert(id);
            if id >= self.next_id {
                self.next_id = id.saturating_add(1);
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                self.scan_elem(ce, depth + 1);
            }
        }
    }

    fn allocate_id(&mut self, preferred: Option<&str>) -> String {
        if let Some(raw) = preferred
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
            && self.used_ids.insert(parsed)
        {
            if parsed >= self.next_id {
                self.next_id = parsed.saturating_add(1);
            }
            return parsed.to_string();
        }
        while self.used_ids.contains(&self.next_id) {
            self.next_id = self.next_id.saturating_add(1);
        }
        let chosen = self.next_id;
        self.used_ids.insert(chosen);
        self.next_id = self.next_id.saturating_add(1);
        chosen.to_string()
    }

    fn allocate_name(&mut self, raw_name: &str, chapter_idx: usize) -> String {
        let low = raw_name.to_ascii_lowercase();
        if self.used_names.insert(low) {
            return raw_name.to_owned();
        }
        let suffix_base = format!("_ch{}", chapter_idx + 1);
        let first_cand = truncate_with_suffix(raw_name, &suffix_base, MAX_BOOKMARK_NAME_LEN);
        if self.used_names.insert(first_cand.to_ascii_lowercase()) {
            return first_cand;
        }
        let mut seq = 2usize;
        loop {
            let suffix = format!("_ch{}_{}", chapter_idx + 1, seq);
            let cand = truncate_with_suffix(raw_name, &suffix, MAX_BOOKMARK_NAME_LEN);
            if self.used_names.insert(cand.to_ascii_lowercase()) {
                return cand;
            }
            seq = seq.saturating_add(1);
        }
    }
}

struct MergedSubdocBlocks {
    blocks: Vec<Arc<OoxmlElement>>,
    trailing_sect: Option<Arc<OoxmlElement>>,
}

#[derive(Default)]
struct ChapterRemapCtx {
    rid_map: BTreeMap<String, String>,
    num_id_map: BTreeMap<String, String>,
    fn_id_map: BTreeMap<String, String>,
    en_id_map: BTreeMap<String, String>,
    comment_id_map: BTreeMap<String, String>,
    para_id_map: BTreeMap<String, String>,
    durable_id_map: BTreeMap<String, String>,
    bm_id_map: BTreeMap<String, String>,
    bm_name_map: BTreeMap<String, String>,
    bib_tag_map: BTreeMap<String, String>,
}

struct FieldInstrToken {
    replace_start: usize,
    replace_end: usize,
    value: String,
    quoted: bool,
    has_escapes: bool,
}

#[derive(Default)]
struct ExtractedRefs {
    body_rids: BTreeSet<String>,
    hf_rids: BTreeSet<String>,
    fn_ids: BTreeSet<String>,
    en_ids: BTreeSet<String>,
    comment_ids: BTreeSet<String>,
    num_ids: BTreeSet<String>,
    style_ids: BTreeSet<String>,
    bib_tags: BTreeSet<String>,
}

type CommentParaMaps = (BTreeMap<String, Vec<String>>, BTreeMap<String, Vec<String>>);

#[derive(Default)]
struct CommentRangeScan {
    has_start: bool,
    has_end: bool,
    has_ref: bool,
    unclosed_start: bool,
    needs_prepend_start: bool,
}

#[derive(Default)]
struct MoveRangeScan {
    has_start: bool,
    unclosed_start: bool,
    needs_prepend_start: bool,
}

#[derive(Default)]
struct ReviewRangeTracker {
    comment_order: Vec<String>,
    comments: BTreeMap<String, CommentRangeScan>,
    move_from_order: Vec<String>,
    move_from: BTreeMap<String, MoveRangeScan>,
    move_to_order: Vec<String>,
    move_to: BTreeMap<String, MoveRangeScan>,
}

#[cfg(test)]
mod tests;
