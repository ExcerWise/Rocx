//! Clean-room bounded Myers document comparison and tracked-redline package generator.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{AuthorIdentity, PartId};
use rocx_store::{
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_NUMBERING, ElementMeta,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    OoxmlText, PrefixTag, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_NUMBERING, StoryScope, TargetMode, TransactionOptions, TreeDocOp, TreePackageStore,
    XmlNamespace, add_relationship, allocate_next_revision_id, ensure_part, ensure_raw_part,
    import_styles_from_template, part_name_key, property_order_rank, read_document_protection,
    upsert_settings_element, validate_package_invariants,
};
use serde::{Deserialize, Serialize};

use crate::authoring::{resolve_timestamp, validate_author_identity};
use crate::error::ReviewError;
use crate::inventory::RevisionInventory;
use crate::limits::{
    MAX_COMPARE_BLOCKS, MAX_COMPARE_TOKENS_PER_PARA, MAX_DIFF_EDIT_STEPS,
    MAX_REVISIONS_PER_DOCUMENT,
};

const MAX_RECURSION_DEPTH: usize = 256;
const MAX_HUNK_DP_CELLS: usize = 4_096;

/// Options controlling document comparison scope, attribution, and diff granularity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareOptions {
    /// Reviewer identity recorded on emitted comparison revisions.
    pub author: AuthorIdentity,
    /// Optional explicit ISO-8601 UTC timestamp overriding the system clock.
    pub date_override: Option<String>,
    /// When `true`, emit `<w:rPrChange>`, `<w:pPrChange>`, and table property changes.
    pub compare_formatting: bool,
    /// When `true`, align tables row-by-row and cell-by-cell.
    pub compare_tables: bool,
    /// When `true`, compare matched header and footer stories.
    pub compare_headers_footers: bool,
    /// When `true`, compare matched footnotes and endnotes stories.
    pub compare_notes: bool,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            author: AuthorIdentity {
                name: "Compare".to_owned(),
                initials: "C".to_owned(),
            },
            date_override: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
        }
    }
}

/// Summary statistics recorded during [`compare_packages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompareStats {
    /// Number of whole blocks wrapped in `<w:ins>`.
    pub inserted_blocks: usize,
    /// Number of whole blocks wrapped in `<w:del>`.
    pub deleted_blocks: usize,
    /// Number of matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Number of matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of property change revisions (`<w:rPrChange>`, `<w:pPrChange>`, table property changes) emitted.
    pub formatting_changes: usize,
    /// Number of diffs that fell back to whole-block replace after hitting a resource bound.
    pub fallback_whole_block_diffs: usize,
}

/// Result produced by [`compare_packages`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareOutcome {
    /// Output `.docx` package containing tracked comparison redlines and `<w:trackRevisions/>`.
    pub package: OoxmlPackage,
    /// Quantitative summary of emitted comparison changes and fallbacks.
    pub stats: CompareStats,
}

mod compare_packages;
pub use self::compare_packages::compare_packages;
pub(crate) use self::compare_packages::{
    bounded_myers_diff, clean_prop_children, enable_track_revisions, flatten_working_package,
    is_rsid_attr, is_story_xml_part, is_transient_wml_meta, strip_rsid_attrs,
};
use self::compare_packages::{text_needs_xml_space_preserve, xml_space_preserve_attr};

mod clone_revised_subtree;
pub(crate) use self::clone_revised_subtree::{
    build_diffed_prop_container, clean_prop_signature, clone_revised_subtree,
    collect_clean_revised_prop_nodes, elem_fingerprint_with_ctx, is_unmapped_hf_ref,
    node_fingerprint_with_ctx, prop_change_local, prop_container_kind, props_equal_with_ctx,
    relative_target_from, remap_relationship_id, sort_prop_children,
};
use self::clone_revised_subtree::{
    canonical_rel_attr_sig, format_fingerprint_attr, node_fingerprint,
};

mod diff_paragraph;
use self::diff_paragraph::{build_link_key, flush_pending_text};
pub(crate) use self::diff_paragraph::{
    clone_fresh_ids, clone_orig_to_deleted, diff_paragraph, emit_span_nodes, extract_ppr_sect_pr,
    find_ppr, sect_pr_semantically_equal, sect_pr_signature, token_text_slice, tokenize_paragraph,
    wrap_diff_span_nodes,
};

mod wrap_row_paragraph;
pub(crate) use self::wrap_row_paragraph::{
    align_block_slices, build_comparable_block, build_marked_row, diff_matched_row,
    emit_matched_pair, pair_hunk_indices, parse_table, row_cells, row_comparable,
    wrap_deleted_block, wrap_inserted_block,
};

mod diff_table;
pub(crate) use self::diff_table::{
    build_body_sect_pr, build_diffed_tbl_grid, collect_matched_hf_pairs, collect_row_pair_plan,
    diff_table, find_notes_part_id, merge_root_bindings, ordered_grid_col_sigs, split_story_blocks,
    table_grids_compatible,
};
use self::diff_table::{compare_body_part, compare_flat_story_part};

mod merge_notes_part;
pub(crate) use self::merge_notes_part::{
    alloc_free_num_id, find_numbering_part_id, index_notes_by_id, index_numbering_defs,
    is_separator_note, match_non_separator_note, semantic_numbering_def_sig,
    sync_numbering_from_revised, sync_referenced_notes, sync_styles_from_revised,
};
use self::merge_notes_part::{build_rev_num_id_remap, compare_matched_notes};

pub(crate) struct SideSyncState {
    pub(crate) rev_flat: OoxmlPackage,
    pub(crate) used_styles: BTreeSet<String>,
    pub(crate) used_num_ids: BTreeSet<String>,
    pub(crate) rev_num_id_remap: BTreeMap<String, String>,
    pub(crate) used_note_refs: BTreeMap<String, BTreeSet<String>>,
    pub(crate) note_id_remap: BTreeMap<(String, String), String>,
    pub(crate) remapped_raw_parts: BTreeMap<PartId, PartId>,
    pub(crate) matched_hf_rev_to_out: BTreeMap<PartId, PartId>,
    pub(crate) remapped_hf_parts: BTreeMap<PartId, PartId>,
}

impl SideSyncState {
    pub(crate) fn fp_ctx<'a>(&'a self, part_id: &'a PartId) -> FingerprintCtx<'a> {
        FingerprintCtx {
            pkg: &self.rev_flat,
            part_id,
            hf_alias: Some(&self.matched_hf_rev_to_out),
            num_id_remap: Some(&self.rev_num_id_remap),
            note_id_remap: Some(&self.note_id_remap),
        }
    }
}

pub(crate) struct PackageSyncCtx<'a> {
    pub(crate) out_pkg: &'a mut OoxmlPackage,
    pub(crate) side: &'a mut SideSyncState,
}

pub(crate) struct SideCompareCtx<'a> {
    pub(crate) author: &'a str,
    pub(crate) date: &'a str,
    pub(crate) next_rev_id: &'a mut i64,
    pub(crate) rev_count: &'a mut usize,
    pub(crate) compare_formatting: bool,
    pub(crate) compare_tables: bool,
    pub(crate) stats: &'a mut CompareStats,
    pub(crate) out_pkg: &'a mut OoxmlPackage,
    pub(crate) side: &'a mut SideSyncState,
}

impl SideCompareCtx<'_> {
    pub(crate) fn orig_fp_ctx<'a>(&'a self, part_id: &'a PartId) -> FingerprintCtx<'a> {
        FingerprintCtx {
            pkg: self.out_pkg,
            part_id,
            hf_alias: None,
            num_id_remap: None,
            note_id_remap: None,
        }
    }

    pub(crate) fn rev_fp_ctx<'a>(&'a self, part_id: &'a PartId) -> FingerprintCtx<'a> {
        self.side.fp_ctx(part_id)
    }

    pub(crate) fn sync_ctx(&mut self) -> PackageSyncCtx<'_> {
        PackageSyncCtx {
            out_pkg: self.out_pkg,
            side: self.side,
        }
    }

    pub(crate) fn alloc_rev_id(&mut self) -> Result<String, ReviewError> {
        if *self.rev_count >= MAX_REVISIONS_PER_DOCUMENT {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "comparison output exceeds {MAX_REVISIONS_PER_DOCUMENT} revisions"
            )));
        }
        *self.rev_count += 1;
        let id = *self.next_rev_id;
        *self.next_rev_id = self
            .next_rev_id
            .checked_add(1)
            .ok_or_else(|| ReviewError::ResourceLimitExceeded("revision ID overflow".into()))?;
        Ok(id.to_string())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct WmlCtx {
    pub(crate) prefix_tag: PrefixTag,
    pub(crate) custom_prefix: Option<Arc<str>>,
    pub(crate) attr_prefix: Option<Arc<str>>,
    pub(crate) needs_wml_binding: bool,
}

impl WmlCtx {
    pub(crate) fn for_part(part: &OoxmlPart) -> Self {
        let bindings = part.root.namespace_bindings();
        if bindings
            .iter()
            .any(|b| b.prefix == "w" && b.namespace == XmlNamespace::Wml)
        {
            return Self {
                prefix_tag: PrefixTag::W,
                custom_prefix: None,
                attr_prefix: Some(Arc::from("w")),
                needs_wml_binding: false,
            };
        }
        if let Some(bound) = bindings
            .iter()
            .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::Wml)
        {
            let prefix = Arc::from(bound.prefix.as_str());
            return Self {
                prefix_tag: PrefixTag::Custom,
                custom_prefix: Some(Arc::clone(&prefix)),
                attr_prefix: Some(prefix),
                needs_wml_binding: false,
            };
        }
        let needs_binding = bindings
            .iter()
            .any(|b| b.prefix.is_empty() && b.namespace == XmlNamespace::Wml);
        Self {
            prefix_tag: PrefixTag::W,
            custom_prefix: None,
            attr_prefix: Some(Arc::from("w")),
            needs_wml_binding: needs_binding,
        }
    }

    pub(crate) fn attr(&self, local: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
        OoxmlAttribute::new(XmlNamespace::Wml, local, self.attr_prefix.clone(), value)
    }

    pub(crate) fn rev_attrs(&self, rev_id: &str, author: &str, date: &str) -> Vec<OoxmlAttribute> {
        vec![
            self.attr("id", rev_id),
            self.attr("author", author),
            self.attr("date", date),
        ]
    }

    pub(crate) fn elem(
        &self,
        id: rocx_contracts::NodeId,
        kind: NodeKind,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        let bindings = if self.needs_wml_binding {
            Arc::from(vec![rocx_store::NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }])
        } else {
            Arc::from([])
        };
        Arc::new(OoxmlElement {
            id,
            kind,
            prefix_tag: self.prefix_tag,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from(local_name),
            meta: ElementMeta::from_parts(self.custom_prefix.clone(), bindings),
            attributes: attributes.into_boxed_slice(),
            children: children.into_boxed_slice(),
        })
    }

    pub(crate) fn generic_wml(
        &self,
        id: rocx_contracts::NodeId,
        local_name: &str,
        attributes: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> Arc<OoxmlElement> {
        self.elem(id, NodeKind::Generic, local_name, attributes, children)
    }

    pub(crate) fn text_elem(
        &self,
        id: rocx_contracts::NodeId,
        text_id: rocx_contracts::NodeId,
        deleted: bool,
        text: &str,
    ) -> Arc<OoxmlElement> {
        let mut attrs = Vec::new();
        if text_needs_xml_space_preserve(text) {
            attrs.push(xml_space_preserve_attr());
        }
        let kind = if deleted {
            NodeKind::DeletedText
        } else {
            NodeKind::Text
        };
        let local = if deleted { "delText" } else { "t" };
        let leaf = OoxmlNode::Text(Arc::new(OoxmlText {
            id: text_id,
            value: Box::from(text),
        }));
        self.elem(id, kind, local, attrs, vec![leaf])
    }
}

// ---------------------------------------------------------------------------
// Bounded clean-room Myers diff engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MyersMove {
    Down(usize),
    Right(usize),
}

#[derive(Clone, Copy)]
pub(crate) struct FingerprintCtx<'a> {
    pub(crate) pkg: &'a OoxmlPackage,
    pub(crate) part_id: &'a PartId,
    pub(crate) hf_alias: Option<&'a BTreeMap<PartId, PartId>>,
    pub(crate) num_id_remap: Option<&'a BTreeMap<String, String>>,
    pub(crate) note_id_remap: Option<&'a BTreeMap<(String, String), String>>,
}

pub(crate) struct PropDiffInput<'a> {
    pub(crate) local: &'a str,
    pub(crate) orig: Option<&'a OoxmlElement>,
    pub(crate) rev: Option<&'a OoxmlElement>,
    pub(crate) live_sect_pr: Option<Arc<OoxmlElement>>,
    pub(crate) src_rev_part: &'a PartId,
    pub(crate) dst_part: &'a PartId,
}

// ---------------------------------------------------------------------------
// Inline paragraph tokenization & bounded diff
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenPayload {
    Word(String),
    Space(String),
    Punct(String),
    RunAtom {
        key: String,
        elem: Arc<OoxmlElement>,
    },
    ParaAtom {
        key: String,
        elem: Arc<OoxmlElement>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkKey {
    pub(crate) attrs_sig: Vec<String>,
    pub(crate) resolved_target: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct InlineToken {
    pub(crate) payload: TokenPayload,
    pub(crate) rpr: Option<Arc<OoxmlElement>>,
    pub(crate) rpr_sig: Vec<String>,
    pub(crate) link_shell: Option<Arc<OoxmlElement>>,
    pub(crate) link_key: Option<LinkKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenMatchKey {
    pub(crate) payload_key: String,
    pub(crate) link_key: Option<LinkKey>,
}

impl InlineToken {
    pub(crate) fn match_key(&self) -> TokenMatchKey {
        let payload_key = match &self.payload {
            TokenPayload::Word(s) => format!("W:{s}"),
            TokenPayload::Space(s) => format!("S:{s}"),
            TokenPayload::Punct(s) => format!("P:{s}"),
            TokenPayload::RunAtom { key, .. } => format!("R:{key}"),
            TokenPayload::ParaAtom { key, .. } => format!("A:{key}"),
        };
        TokenMatchKey {
            payload_key,
            link_key: self.link_key.clone(),
        }
    }
}

struct TokenAccumulator<'a> {
    fctx: FingerprintCtx<'a>,
    tokens: Vec<InlineToken>,
    pending_text: String,
    pending_rpr: Option<Arc<OoxmlElement>>,
    pending_rpr_sig: Vec<String>,
    pending_link_shell: Option<Arc<OoxmlElement>>,
    pending_link_key: Option<LinkKey>,
}

impl<'a> TokenAccumulator<'a> {
    fn new(fctx: FingerprintCtx<'a>) -> Self {
        Self {
            fctx,
            tokens: Vec::new(),
            pending_text: String::new(),
            pending_rpr: None,
            pending_rpr_sig: Vec::new(),
            pending_link_shell: None,
            pending_link_key: None,
        }
    }

    fn flush(&mut self) {
        flush_pending_text(
            &mut self.pending_text,
            &self.pending_rpr,
            &self.pending_rpr_sig,
            &self.pending_link_shell,
            &self.pending_link_key,
            &mut self.tokens,
        );
    }

    fn push_text_with_style(
        &mut self,
        text: &str,
        rpr: Option<Arc<OoxmlElement>>,
        rpr_sig: Vec<String>,
        link_shell: &Option<Arc<OoxmlElement>>,
        link_key: &Option<LinkKey>,
    ) {
        let same_ctx = self.pending_rpr_sig == rpr_sig && self.pending_link_key == *link_key;
        if !same_ctx {
            self.flush();
            self.pending_rpr = rpr;
            self.pending_rpr_sig = rpr_sig;
            self.pending_link_shell = link_shell.clone();
            self.pending_link_key = link_key.clone();
        }
        self.pending_text.push_str(text);
    }

    fn walk_run(
        &mut self,
        run: &OoxmlElement,
        link_shell: &Option<Arc<OoxmlElement>>,
        link_key: &Option<LinkKey>,
    ) {
        let rpr = run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::RunProperties || c.is_wml("rPr"))
            .cloned();
        let rpr_sig = clean_prop_signature(rpr.as_deref(), false, Some(self.fctx));

        for child in &run.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
                continue;
            }
            if ce.kind == NodeKind::Text
                || (ce.namespace == XmlNamespace::Wml && ce.local_name.as_ref() == "t")
            {
                let mut buf = String::new();
                for leaf in &ce.children {
                    if let Some(t) = leaf.as_text() {
                        buf.push_str(&t.value);
                    }
                }
                self.push_text_with_style(&buf, rpr.clone(), rpr_sig.clone(), link_shell, link_key);
                continue;
            }
            self.flush();
            self.tokens.push(InlineToken {
                payload: TokenPayload::RunAtom {
                    key: elem_fingerprint_with_ctx(ce, 0, Some(self.fctx)),
                    elem: Arc::clone(ce),
                },
                rpr: rpr.clone(),
                rpr_sig: rpr_sig.clone(),
                link_shell: link_shell.clone(),
                link_key: link_key.clone(),
            });
        }
    }

    fn walk_para_children(
        &mut self,
        children: &[OoxmlNode],
        link_shell: Option<Arc<OoxmlElement>>,
        link_key: Option<LinkKey>,
    ) {
        for child in children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::ParagraphProperties || ce.is_wml("pPr") {
                continue;
            }
            if ce.kind == NodeKind::Run || ce.is_wml("r") {
                self.walk_run(ce, &link_shell, &link_key);
                continue;
            }
            if ce.kind == NodeKind::Hyperlink || ce.is_wml("hyperlink") {
                self.flush();
                let hk = build_link_key(ce, self.fctx);
                let shell = Arc::clone(ce);
                self.walk_para_children(&ce.children, Some(shell), Some(hk));
                self.flush();
                continue;
            }
            self.flush();
            self.tokens.push(InlineToken {
                payload: TokenPayload::ParaAtom {
                    key: elem_fingerprint_with_ctx(ce, 0, Some(self.fctx)),
                    elem: Arc::clone(ce),
                },
                rpr: None,
                rpr_sig: Vec::new(),
                link_shell: link_shell.clone(),
                link_key: link_key.clone(),
            });
        }
    }
}

pub(crate) enum ParaDiffResult {
    Unchanged(Arc<OoxmlElement>),
    Modified(Arc<OoxmlElement>),
    ReplaceWholeBlock,
    FallbackWholeBlock,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmitKind {
    Equal,
    Delete,
    Insert,
}

pub(crate) struct EmittedSpanItem<'a> {
    pub(crate) kind: EmitKind,
    pub(crate) orig_tok: Option<&'a InlineToken>,
    pub(crate) rev_tok: Option<&'a InlineToken>,
}

pub(crate) struct EmitParaRunCtx<'a> {
    pub(crate) builder: &'a WmlCtx,
    pub(crate) orig_part: &'a PartId,
    pub(crate) rev_part: &'a PartId,
}

// ---------------------------------------------------------------------------
// Block alignment, hunk pairing, table comparison & story wiring
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockKind {
    Paragraph,
    Table,
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct ComparableBlock {
    pub(crate) kind: BlockKind,
    pub(crate) fingerprint: String,
    pub(crate) text_tokens: BTreeSet<String>,
    pub(crate) elem: Arc<OoxmlElement>,
}

// ---------------------------------------------------------------------------
// Table alignment and row/cell revision emission
// ---------------------------------------------------------------------------

pub(crate) struct ParsedTable<'a> {
    pub(crate) tbl_pr: Option<&'a Arc<OoxmlElement>>,
    pub(crate) tbl_grid: Option<&'a Arc<OoxmlElement>>,
    pub(crate) rows: Vec<Arc<OoxmlElement>>,
}

struct NumberingMergeState<'a> {
    existing_nums: BTreeSet<String>,
    existing_abstracts: BTreeSet<String>,
    imported_abstracts: BTreeMap<String, String>,
    referenced_styles: BTreeSet<String>,
    abstracts_vec: Vec<OoxmlNode>,
    nums_vec: Vec<OoxmlNode>,
    tail_vec: Vec<OoxmlNode>,
    rev_abstracts: &'a BTreeMap<String, Arc<OoxmlElement>>,
    alloc: NodeIdAllocator,
    changed: bool,
}

struct NotesSyncSpec<'a> {
    ref_local: &'a str,
    rel_type: &'a str,
    default_path: &'a str,
    content_type: &'a str,
    root_local: &'a str,
}

struct NoteSyncInput<'a> {
    ref_local: &'a str,
    rev_pid: &'a PartId,
    rev_part: &'a OoxmlPart,
    created: bool,
    needed_ids: &'a BTreeSet<String>,
    rev_notes: &'a BTreeMap<String, Arc<OoxmlElement>>,
    rev_separators: &'a [Arc<OoxmlElement>],
}

#[cfg(test)]
mod tests;
