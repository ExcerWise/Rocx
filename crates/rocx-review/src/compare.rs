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

/// Compares `original` against `revised` without mutating either input package and generates
/// a redlined comparison package with `<w:trackRevisions/>` enabled.
///
/// Whole-block additions and removals are emitted as `<w:ins><w:p|tbl>` and `<w:del><w:p|tbl>`
/// wrappers (`NodeKind::Generic`) rather than paragraph-mark revisions; this is the intentional
/// M7 engine representation aligned with `rocx-store` (`AcceptRevisionIds`/`RejectRevisionIds`)
/// and `rocx-layout` (`block_revision_kind`) D9 resolution.
pub fn compare_packages(
    original: &OoxmlPackage,
    revised: &OoxmlPackage,
    opts: &CompareOptions,
) -> Result<CompareOutcome, ReviewError> {
    validate_author_identity(&opts.author)?;
    let date = resolve_timestamp(opts.date_override.as_deref())?;

    let mut out_pkg = flatten_working_package(original)?;
    let rev_flat = flatten_working_package(revised)?;

    if read_document_protection(&out_pkg).enforced {
        upsert_settings_element(&mut out_pkg, "documentProtection", None)?;
    }
    let next_rev_id = allocate_next_revision_id(&out_pkg)?;
    let matched_hf = collect_matched_hf_pairs(&out_pkg, &rev_flat);
    let mut matched_hf_rev_to_out = BTreeMap::new();
    for (orig_pid, rev_pid) in &matched_hf {
        matched_hf_rev_to_out.insert(rev_pid.clone(), orig_pid.clone());
    }
    let rev_num_id_remap = build_rev_num_id_remap(&out_pkg, &rev_flat);

    let mut rev_count = 0usize;
    let mut next_rev_id_val = next_rev_id;
    let mut stats = CompareStats::default();
    let mut side = SideSyncState {
        rev_flat,
        used_styles: BTreeSet::new(),
        used_num_ids: BTreeSet::new(),
        rev_num_id_remap,
        used_note_refs: BTreeMap::new(),
        note_id_remap: BTreeMap::new(),
        remapped_raw_parts: BTreeMap::new(),
        matched_hf_rev_to_out,
        remapped_hf_parts: BTreeMap::new(),
    };

    {
        let mut ctx = SideCompareCtx {
            author: &opts.author.name,
            date: &date,
            next_rev_id: &mut next_rev_id_val,
            rev_count: &mut rev_count,
            compare_formatting: opts.compare_formatting,
            compare_tables: opts.compare_tables,
            stats: &mut stats,
            out_pkg: &mut out_pkg,
            side: &mut side,
        };

        compare_body_part(&mut ctx)?;
        if opts.compare_headers_footers {
            for (orig_pid, rev_pid) in &matched_hf {
                compare_flat_story_part(orig_pid, rev_pid, &mut ctx)?;
            }
        }
        if opts.compare_notes {
            compare_matched_notes(&mut ctx)?;
        }
    }

    let mut sync = PackageSyncCtx {
        out_pkg: &mut out_pkg,
        side: &mut side,
    };
    sync_referenced_notes(&mut sync)?;
    for _ in 0..2 {
        let prev_styles = sync.side.used_styles.len();
        let prev_nums = sync.side.used_num_ids.len();
        sync_styles_from_revised(&mut sync)?;
        sync_numbering_from_revised(&mut sync)?;
        if sync.side.used_styles.len() == prev_styles && sync.side.used_num_ids.len() == prev_nums {
            break;
        }
    }
    enable_track_revisions(&mut out_pkg)?;

    validate_package_invariants(&out_pkg)?;
    let _ = RevisionInventory::scan(&out_pkg)?;

    Ok(CompareOutcome {
        package: out_pkg,
        stats,
    })
}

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

fn xml_space_preserve_attr() -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::Xml,
        "space",
        Some(Arc::from("xml")),
        "preserve",
    )
}

fn text_needs_xml_space_preserve(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

pub(crate) fn flatten_working_package(pkg: &OoxmlPackage) -> Result<OoxmlPackage, ReviewError> {
    let inv = RevisionInventory::scan(pkg)?;
    let has_residual = package_has_any_revision_nodes(pkg);
    if inv.groups.is_empty() && !has_residual {
        return Ok(pkg.clone());
    }
    let mut working = pkg.clone();
    if read_document_protection(&working).enforced {
        upsert_settings_element(&mut working, "documentProtection", None)?;
    }

    let mut all_ids = BTreeSet::new();
    for group in &inv.groups {
        all_ids.extend(group.revision_ids.iter().cloned());
        for atom in &group.atoms {
            all_ids.insert(atom.revision_id().to_owned());
        }
    }

    if !all_ids.is_empty() {
        let mut store = TreePackageStore::new(working);
        let op = TreeDocOp::AcceptRevisionIds {
            revision_ids: all_ids,
        };
        if store
            .transact_story(StoryScope::Body, [op], TransactionOptions::interactive())
            .is_err()
        {
            for group in &inv.groups {
                if group.revision_ids.is_empty() {
                    continue;
                }
                let op = TreeDocOp::AcceptRevisionIds {
                    revision_ids: group.revision_ids.clone(),
                };
                let _ =
                    store.transact_story(StoryScope::Body, [op], TransactionOptions::interactive());
            }
        }
        working = store.package().clone();
    }

    strip_residual_revisions_in_all_stories(&mut working)?;
    Ok(working)
}

fn is_revision_markup_name(local: &str) -> bool {
    matches!(
        local,
        "ins"
            | "del"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "moveFrom"
            | "moveTo"
            | "moveFromRangeStart"
            | "moveFromRangeEnd"
            | "moveToRangeStart"
            | "moveToRangeEnd"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
            | "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    )
}

fn elem_has_revision_nodes(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_RECURSION_DEPTH {
        return false;
    }
    if elem.namespace == XmlNamespace::Wml && is_revision_markup_name(&elem.local_name) {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_has_revision_nodes(ce, depth + 1))
    })
}

pub(crate) fn is_story_xml_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes"
        )
}

fn package_has_any_revision_nodes(pkg: &OoxmlPackage) -> bool {
    pkg.parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .any(|p| elem_has_revision_nodes(&p.root, 0))
}

fn strip_residual_revisions_in_all_stories(pkg: &mut OoxmlPackage) -> Result<(), ReviewError> {
    let story_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p) && elem_has_revision_nodes(&p.root, 0))
        .map(|p| p.part_id.clone())
        .collect();
    for pid in story_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let mut alloc = NodeIdAllocator::new();
        let next_nodes = strip_accept_elem(&part.root, false, &mut alloc, 0);
        if let Some(OoxmlNode::Element(new_root)) = next_nodes.into_iter().next() {
            ensure_part(
                pkg,
                OoxmlPart {
                    part_id: part.part_id,
                    content_type: part.content_type,
                    root: new_root,
                },
            )?;
        }
    }
    Ok(())
}

fn tr_has_deleted_marker(tr: &OoxmlElement) -> bool {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .is_some_and(|trpr| {
            trpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("del"))
        })
}

fn is_prop_container_name(local: &str) -> bool {
    matches!(
        local,
        "pPr" | "rPr" | "numPr" | "tblPr" | "tblPrEx" | "trPr" | "tcPr" | "sectPr" | "tblGrid"
    )
}

fn is_table_row_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::TableRow || elem.is_wml("tr")
}

fn should_drop_unwrapped_residual_wml(local: &str) -> bool {
    matches!(
        local,
        "del"
            | "delInstrText"
            | "moveFrom"
            | "moveFromRangeStart"
            | "moveFromRangeEnd"
            | "moveToRangeStart"
            | "moveToRangeEnd"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
    )
}

fn clone_accept_elem_with_children(
    elem: &OoxmlElement,
    next_children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: next_children.into_boxed_slice(),
    })
}

fn strip_accept_table_rows(
    tbl: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    let row_count = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_table_row_elem(e))
        .count();
    let del_count = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| is_table_row_elem(e) && tr_has_deleted_marker(e))
        .count();
    let drop_deleted_rows = del_count > 0 && del_count < row_count;

    let mut next_children = Vec::with_capacity(tbl.children.len());
    for child in &tbl.children {
        match child {
            OoxmlNode::Text(t) => next_children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                if drop_deleted_rows && is_table_row_elem(ce) && tr_has_deleted_marker(ce) {
                    continue;
                }
                next_children.extend(strip_accept_elem(ce, false, alloc, depth + 1));
            }
        }
    }
    clone_accept_elem_with_children(tbl, next_children, alloc)
}

fn strip_accept_elem(
    elem: &OoxmlElement,
    in_prop_container: bool,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Vec<OoxmlNode> {
    if depth > MAX_RECURSION_DEPTH {
        return vec![OoxmlNode::Element(clone_fresh_ids(elem, alloc))];
    }
    if elem.namespace == XmlNamespace::Wml {
        let local = elem.local_name.as_ref();
        if in_prop_container && is_revision_markup_name(local) {
            return Vec::new();
        }
        if !in_prop_container && should_drop_unwrapped_residual_wml(local) {
            return Vec::new();
        }
        if !in_prop_container && matches!(local, "ins" | "moveTo") {
            return strip_accept_children(&elem.children, false, alloc, depth);
        }
    }
    if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
        return vec![OoxmlNode::Element(strip_accept_table_rows(
            elem, alloc, depth,
        ))];
    }

    let child_in_prop = in_prop_container
        || (elem.namespace == XmlNamespace::Wml && is_prop_container_name(&elem.local_name));
    let next_children = strip_accept_children(&elem.children, child_in_prop, alloc, depth);
    let is_emptied_rpr = (elem.kind == NodeKind::RunProperties || elem.is_wml("rPr"))
        && next_children.is_empty()
        && !elem.children.is_empty();
    if is_emptied_rpr {
        return Vec::new();
    }
    vec![OoxmlNode::Element(clone_accept_elem_with_children(
        elem,
        next_children,
        alloc,
    ))]
}

fn strip_accept_children(
    children: &[OoxmlNode],
    in_prop_container: bool,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        match child {
            OoxmlNode::Text(t) => out.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                out.extend(strip_accept_elem(ce, in_prop_container, alloc, depth + 1));
            }
        }
    }
    out
}

pub(crate) fn enable_track_revisions(pkg: &mut OoxmlPackage) -> Result<(), ReviewError> {
    let mut store = TreePackageStore::new(pkg.clone());
    store.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetTrackRevisions { enabled: true }],
        TransactionOptions::interactive(),
    )?;
    *pkg = store.package().clone();
    Ok(())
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

pub(crate) fn bounded_myers_diff<T: Eq>(a: &[T], b: &[T], max_steps: usize) -> Option<Vec<DiffOp>> {
    let min_len = a.len().min(b.len());
    let mut prefix = 0usize;
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    let rem_a = a.len() - prefix;
    let rem_b = b.len() - prefix;
    let max_suffix = rem_a.min(rem_b);
    while suffix < max_suffix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];
    let mid_ops = if mid_a.is_empty() {
        (0..mid_b.len()).map(DiffOp::Insert).collect()
    } else if mid_b.is_empty() {
        (0..mid_a.len()).map(DiffOp::Delete).collect()
    } else {
        myers_core(mid_a, mid_b, max_steps)?
    };

    let mut out = Vec::with_capacity(prefix + mid_ops.len() + suffix);
    for i in 0..prefix {
        out.push(DiffOp::Equal(i, i));
    }
    for op in mid_ops {
        out.push(match op {
            DiffOp::Equal(i, j) => DiffOp::Equal(i + prefix, j + prefix),
            DiffOp::Delete(i) => DiffOp::Delete(i + prefix),
            DiffOp::Insert(j) => DiffOp::Insert(j + prefix),
        });
    }
    let tail_a = a.len() - suffix;
    let tail_b = b.len() - suffix;
    for s in 0..suffix {
        out.push(DiffOp::Equal(tail_a + s, tail_b + s));
    }
    Some(out)
}

fn myers_core<T: Eq>(a: &[T], b: &[T], max_steps: usize) -> Option<Vec<DiffOp>> {
    let n = a.len();
    let m = b.len();
    let mut snake0 = 0usize;
    while snake0 < n && snake0 < m && a[snake0] == b[snake0] {
        snake0 += 1;
    }
    let mut trace: Vec<Vec<Option<usize>>> = vec![vec![Some(snake0)]];
    if snake0 == n && snake0 == m {
        return Some(backtrack_myers(&trace, 0, n, m));
    }

    let mut steps = 0usize;
    let max_d = n + m;
    for d in 1..=max_d {
        let prev = trace.last()?;
        let mut row = Vec::with_capacity(d + 1);
        for step_idx in 0..=d {
            steps += 1;
            if steps > max_steps {
                return None;
            }
            let x_end = expand_myers_cell(a, b, prev, d, step_idx);
            row.push(x_end);
            if x_end == Some(n) {
                let k = -(d as isize) + 2 * (step_idx as isize);
                let y_end = (n as isize - k) as usize;
                if y_end == m {
                    trace.push(row);
                    return Some(backtrack_myers(&trace, step_idx, n, m));
                }
            }
        }
        trace.push(row);
    }
    None
}

fn expand_myers_cell<T: Eq>(
    a: &[T],
    b: &[T],
    prev: &[Option<usize>],
    d: usize,
    step_idx: usize,
) -> Option<usize> {
    let n = a.len();
    let m = b.len();
    let choice = choose_myers_step(prev, step_idx, d, n, m)?;
    let k = -(d as isize) + 2 * (step_idx as isize);
    let mut x = match choice {
        MyersMove::Down(px) | MyersMove::Right(px) => px,
    };
    let mut y = (x as isize - k) as usize;
    while x < n && y < m && a[x] == b[y] {
        x += 1;
        y += 1;
    }
    Some(x)
}

fn choose_myers_step(
    prev: &[Option<usize>],
    step_idx: usize,
    d: usize,
    n: usize,
    m: usize,
) -> Option<MyersMove> {
    let k = -(d as isize) + 2 * (step_idx as isize);
    let down = if step_idx < d {
        prev[step_idx].filter(|&px| {
            let py = px as isize - k;
            py >= 0 && (py as usize) <= m
        })
    } else {
        None
    };
    let right = if step_idx > 0 {
        prev[step_idx - 1].and_then(|px| {
            let nx = px + 1;
            let ny = nx as isize - k;
            (nx <= n && ny >= 0 && (ny as usize) <= m).then_some(nx)
        })
    } else {
        None
    };

    match (down, right) {
        (Some(dx), Some(rx)) => {
            if dx >= rx {
                Some(MyersMove::Down(dx))
            } else {
                Some(MyersMove::Right(rx))
            }
        }
        (Some(dx), None) => Some(MyersMove::Down(dx)),
        (None, Some(rx)) => Some(MyersMove::Right(rx)),
        (None, None) => None,
    }
}

fn backtrack_myers(
    trace: &[Vec<Option<usize>>],
    final_step_idx: usize,
    n: usize,
    m: usize,
) -> Vec<DiffOp> {
    let mut rev_ops = Vec::new();
    let mut step_idx = final_step_idx;

    for d in (1..trace.len()).rev() {
        let Some(curr_x) = trace[d][step_idx] else {
            break;
        };
        let prev = &trace[d - 1];
        let k = -(d as isize) + 2 * (step_idx as isize);
        let Some(mv) = choose_myers_step(prev, step_idx, d, n, m) else {
            break;
        };
        let x_start = match mv {
            MyersMove::Down(px) | MyersMove::Right(px) => px,
        };
        let y_start = (x_start as isize - k) as usize;
        for snake_off in (0..(curr_x - x_start)).rev() {
            rev_ops.push(DiffOp::Equal(x_start + snake_off, y_start + snake_off));
        }
        match mv {
            MyersMove::Down(_) => {
                rev_ops.push(DiffOp::Insert(y_start - 1));
            }
            MyersMove::Right(_) => {
                rev_ops.push(DiffOp::Delete(x_start - 1));
                step_idx -= 1;
            }
        }
    }

    if let Some(Some(snake0)) = trace.first().and_then(|r| r.first()) {
        for i in (0..*snake0).rev() {
            rev_ops.push(DiffOp::Equal(i, i));
        }
    }
    rev_ops.reverse();
    rev_ops
}

// ---------------------------------------------------------------------------
// Property normalization, equality & *PrChange helpers
// ---------------------------------------------------------------------------

pub(crate) fn is_rsid_attr(attr: &OoxmlAttribute) -> bool {
    attr.namespace == XmlNamespace::Wml && attr.local_name.starts_with("rsid")
}

pub(crate) fn is_transient_wml_meta(elem: &OoxmlElement, ignore_sect_pr: bool) -> bool {
    if elem.namespace != XmlNamespace::Wml {
        return false;
    }
    let local = elem.local_name.as_ref();
    matches!(
        local,
        "rsid"
            | "rsids"
            | "ins"
            | "del"
            | "cellIns"
            | "cellDel"
            | "cellMerge"
            | "numberingChange"
            | "delInstrText"
            | "moveFrom"
            | "moveTo"
            | "customXmlInsRangeStart"
            | "customXmlInsRangeEnd"
            | "customXmlDelRangeStart"
            | "customXmlDelRangeEnd"
            | "customXmlMoveFromRangeStart"
            | "customXmlMoveFromRangeEnd"
            | "customXmlMoveToRangeStart"
            | "customXmlMoveToRangeEnd"
            | "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    ) || (ignore_sect_pr && local == "sectPr")
}

pub(crate) fn strip_rsid_attrs(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(strip_rsid_attrs(ce, alloc)),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn clean_prop_children(
    container: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let Some(cont) = container else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &cont.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_transient_wml_meta(ce, ignore_sect_pr) {
            continue;
        }
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            let inner = clean_prop_children(Some(ce), false, alloc);
            if !inner.is_empty() {
                out.push(OoxmlNode::Element(Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    kind: NodeKind::RunProperties,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: Box::new([]),
                    children: inner.into_boxed_slice(),
                })));
            }
            continue;
        }
        out.push(OoxmlNode::Element(strip_rsid_attrs(ce, alloc)));
    }
    out
}

#[derive(Clone, Copy)]
pub(crate) struct FingerprintCtx<'a> {
    pub(crate) pkg: &'a OoxmlPackage,
    pub(crate) part_id: &'a PartId,
    pub(crate) hf_alias: Option<&'a BTreeMap<PartId, PartId>>,
    pub(crate) num_id_remap: Option<&'a BTreeMap<String, String>>,
    pub(crate) note_id_remap: Option<&'a BTreeMap<(String, String), String>>,
}

fn hash128_hex(bytes: &[u8]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 = h2
            .wrapping_add(u64::from(b))
            .wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h2 ^= h2 >> 30;
    }
    format!("{h1:016x}{h2:016x}")
}

fn canonical_rel_attr_sig(fctx: FingerprintCtx<'_>, rid: &str) -> String {
    let Some(rel) = fctx.pkg.relationships().find_by_id(Some(fctx.part_id), rid) else {
        return format!("missing:{rid}");
    };
    if rel.target_mode == TargetMode::External {
        return format!("ext|{}|{}", rel.rel_type, rel.raw_target);
    }
    let Some(target) = rel.resolved_target.as_ref() else {
        return format!("unresolved|{}|{}", rel.rel_type, rel.raw_target);
    };
    if !matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(raw_bytes) = fctx.pkg.raw_part(target)
    {
        return format!(
            "raw|{}|{}|{}",
            rel.rel_type,
            raw_bytes.len(),
            hash128_hex(raw_bytes)
        );
    }
    let canonical = fctx.hf_alias.and_then(|m| m.get(target)).unwrap_or(target);
    let canon_key = part_name_key(canonical.as_str());
    if !matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(part) = fctx.pkg.part(target)
        && !is_story_xml_part(part)
    {
        let part_fp = elem_fingerprint_with_ctx(&part.root, 0, None);
        if rel.rel_type == rocx_store::REL_TYPE_IMAGE {
            return format!("imgxml|{}|{part_fp}", rel.rel_type);
        }
        return format!("xml|{}|{}|{part_fp}", rel.rel_type, canon_key);
    }
    format!("int|{}|{}", rel.rel_type, canon_key)
}

fn format_fingerprint_attr(
    elem: &OoxmlElement,
    attr: &OoxmlAttribute,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if attr.namespace == XmlNamespace::Rels
        && let Some(fctx) = ctx
    {
        let resolved = canonical_rel_attr_sig(fctx, &attr.value);
        return format!("{}|{}={resolved}", attr.namespace.as_str(), attr.local_name);
    }
    if attr.namespace == XmlNamespace::Wml
        && attr.local_name.as_ref() == "val"
        && elem.is_wml("numId")
        && let Some(fctx) = ctx
        && let Some(remap) = fctx.num_id_remap
        && let Some(mapped) = remap.get(attr.value.as_ref())
    {
        return format!("{}|{}={mapped}", attr.namespace.as_str(), attr.local_name);
    }
    if attr.namespace == XmlNamespace::Wml
        && attr.local_name.as_ref() == "id"
        && matches!(
            elem.local_name.as_ref(),
            "footnoteReference" | "endnoteReference"
        )
        && let Some(fctx) = ctx
        && let Some(remap) = fctx.note_id_remap
        && let Some(mapped) = remap.get(&(
            elem.local_name.as_ref().to_owned(),
            attr.value.as_ref().to_owned(),
        ))
    {
        return format!("{}|{}={mapped}", attr.namespace.as_str(), attr.local_name);
    }
    format!(
        "{}|{}={}",
        attr.namespace.as_str(),
        attr.local_name,
        attr.value
    )
}

fn node_fingerprint(node: &OoxmlNode, depth: usize) -> String {
    node_fingerprint_with_ctx(node, depth, None)
}

pub(crate) fn node_fingerprint_with_ctx(
    node: &OoxmlNode,
    depth: usize,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if depth > MAX_RECURSION_DEPTH {
        return String::new();
    }
    match node {
        OoxmlNode::Text(t) => format!("#{}", t.value),
        OoxmlNode::Element(e) => elem_fingerprint_with_ctx(e, depth, ctx),
    }
}

pub(crate) fn elem_fingerprint_with_ctx(
    elem: &OoxmlElement,
    depth: usize,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if depth > MAX_RECURSION_DEPTH {
        return elem.local_name.as_ref().to_owned();
    }
    let mut attrs: Vec<String> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .filter(|a| !(a.namespace == XmlNamespace::Xml && a.local_name.as_ref() == "space"))
        .filter(|a| {
            !(a.namespace == XmlNamespace::W14
                && matches!(a.local_name.as_ref(), "paraId" | "textId"))
        })
        .map(|a| format_fingerprint_attr(elem, a, ctx))
        .collect();
    attrs.sort();
    let children: Vec<String> = elem
        .children
        .iter()
        .filter(|c| {
            c.as_element()
                .is_none_or(|ce| !is_transient_wml_meta(ce, false))
        })
        .map(|c| node_fingerprint_with_ctx(c, depth + 1, ctx))
        .collect();
    format!(
        "{}:{}({})[{}]",
        elem.namespace.as_str(),
        elem.local_name,
        attrs.join(","),
        children.join("|")
    )
}

pub(crate) fn clean_prop_signature(
    container: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    ctx: Option<FingerprintCtx<'_>>,
) -> Vec<String> {
    let mut dummy = NodeIdAllocator::new();
    let nodes = clean_prop_children(container, ignore_sect_pr, &mut dummy);
    let mut sigs: Vec<String> = nodes
        .iter()
        .map(|n| node_fingerprint_with_ctx(n, 0, ctx))
        .collect();
    sigs.sort();
    sigs
}

pub(crate) fn props_equal_with_ctx(
    orig: Option<&OoxmlElement>,
    rev: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    orig_ctx: Option<FingerprintCtx<'_>>,
    rev_ctx: Option<FingerprintCtx<'_>>,
) -> bool {
    clean_prop_signature(orig, ignore_sect_pr, orig_ctx)
        == clean_prop_signature(rev, ignore_sect_pr, rev_ctx)
}

pub(crate) fn sort_prop_children(
    container_local: &str,
    children: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    if container_local == "pPr" {
        return sort_ppr_children(children);
    }
    let change_local = match container_local {
        "tblPr" => "tblPrChange",
        "tblPrEx" => "tblPrExChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        _ => "rPrChange",
    };
    let change_rank = property_order_rank(container_local, &XmlNamespace::Wml, change_local)
        .unwrap_or(usize::MAX);
    let mut ranked = Vec::new();
    let mut unranked = Vec::new();
    let mut trailing = Vec::new();

    for (seq, node) in children.into_iter().enumerate() {
        let Some(ce) = node.as_element() else {
            unranked.push(node);
            continue;
        };
        if let Some(rank) = property_order_rank(container_local, &ce.namespace, &ce.local_name) {
            if rank >= change_rank {
                trailing.push((rank, seq, node));
            } else {
                ranked.push((rank, seq, node));
            }
        } else {
            unranked.push(node);
        }
    }
    ranked.sort_by_key(|(r, s, _)| (*r, *s));
    trailing.sort_by_key(|(r, s, _)| (*r, *s));
    let mut out: Vec<OoxmlNode> = ranked.into_iter().map(|(_, _, n)| n).collect();
    out.extend(unranked);
    out.extend(trailing.into_iter().map(|(_, _, n)| n));
    out
}

fn sort_ppr_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    let rpr_rank = property_order_rank("pPr", &XmlNamespace::Wml, "rPr").unwrap_or(usize::MAX - 2);
    let mut before = Vec::new();
    let mut unranked = Vec::new();
    let mut rprs = Vec::new();
    let mut after = Vec::new();

    for (seq, node) in children.into_iter().enumerate() {
        let Some(ce) = node.as_element() else {
            unranked.push(node);
            continue;
        };
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            rprs.push(node);
        } else if let Some(rank) = property_order_rank("pPr", &ce.namespace, &ce.local_name) {
            if rank < rpr_rank {
                before.push((rank, seq, node));
            } else {
                after.push((rank, seq, node));
            }
        } else {
            unranked.push(node);
        }
    }
    before.sort_by_key(|(r, s, _)| (*r, *s));
    after.sort_by_key(|(r, s, _)| (*r, *s));
    let mut out: Vec<OoxmlNode> = before.into_iter().map(|(_, _, n)| n).collect();
    out.extend(unranked);
    out.extend(rprs);
    out.extend(after.into_iter().map(|(_, _, n)| n));
    out
}

pub(crate) fn prop_container_kind(local: &str) -> NodeKind {
    match local {
        "pPr" => NodeKind::ParagraphProperties,
        "rPr" => NodeKind::RunProperties,
        "tblPr" => NodeKind::TableProperties,
        _ => NodeKind::Generic,
    }
}

pub(crate) fn prop_change_local(container_local: &str) -> &'static str {
    match container_local {
        "pPr" => "pPrChange",
        "rPr" => "rPrChange",
        "tblPr" => "tblPrChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        _ => "rPrChange",
    }
}

pub(crate) struct PropDiffInput<'a> {
    pub(crate) local: &'a str,
    pub(crate) orig: Option<&'a OoxmlElement>,
    pub(crate) rev: Option<&'a OoxmlElement>,
    pub(crate) live_sect_pr: Option<Arc<OoxmlElement>>,
    pub(crate) src_rev_part: &'a PartId,
    pub(crate) dst_part: &'a PartId,
}

pub(crate) fn collect_clean_revised_prop_nodes(
    rev_el: &OoxmlElement,
    ignore_sect: bool,
    src_rev_part: &PartId,
    dst_part: &PartId,
    builder: &WmlCtx,
    sync: &mut PackageSyncCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let mut rev_nodes = Vec::new();
    for child in &rev_el.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_transient_wml_meta(ce, ignore_sect) {
            continue;
        }
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            let inner = collect_clean_revised_prop_nodes(
                ce,
                false,
                src_rev_part,
                dst_part,
                builder,
                sync,
                alloc,
            )?;
            if !inner.is_empty() {
                rev_nodes.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::RunProperties,
                    "rPr",
                    Vec::new(),
                    inner,
                )));
            }
            continue;
        }
        rev_nodes.push(OoxmlNode::Element(clone_revised_subtree(
            ce,
            builder,
            sync,
            src_rev_part,
            dst_part,
            alloc,
        )?));
    }
    Ok(rev_nodes)
}

pub(crate) fn build_diffed_prop_container(
    input: &PropDiffInput<'_>,
    builder: &WmlCtx,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let ignore_sect = input.local == "pPr";
    let kind = prop_container_kind(input.local);

    if !ctx.compare_formatting {
        let mut nodes = clean_prop_children(input.orig, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty())
                .then(|| builder.elem(alloc.alloc(), kind, input.local, vec![], sorted)),
            false,
        ));
    }

    let equal = props_equal_with_ctx(
        input.orig,
        input.rev,
        ignore_sect,
        Some(ctx.orig_fp_ctx(input.dst_part)),
        Some(ctx.rev_fp_ctx(input.src_rev_part)),
    );
    let mut rev_nodes = match input.rev {
        Some(rev_el) => {
            let mut sync = ctx.sync_ctx();
            collect_clean_revised_prop_nodes(
                rev_el,
                ignore_sect,
                input.src_rev_part,
                input.dst_part,
                builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };
    if let Some(sp) = input.live_sect_pr.clone() {
        rev_nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
    }
    if !equal {
        let rev_id = ctx.alloc_rev_id()?;
        ctx.stats.formatting_changes += 1;
        let orig_snap = clean_prop_children(input.orig, ignore_sect, alloc);
        let snap_container = builder.elem(alloc.alloc(), kind, input.local, Vec::new(), orig_snap);
        let attrs = builder.rev_attrs(&rev_id, ctx.author, ctx.date);
        let change_el = builder.generic_wml(
            alloc.alloc(),
            prop_change_local(input.local),
            attrs,
            vec![OoxmlNode::Element(snap_container)],
        );
        rev_nodes.push(OoxmlNode::Element(change_el));
    }

    let sorted = sort_prop_children(input.local, rev_nodes);
    let container = (!sorted.is_empty())
        .then(|| builder.elem(alloc.alloc(), kind, input.local, vec![], sorted));
    Ok((container, !equal))
}

// ---------------------------------------------------------------------------
// Subtree cloning, deleted conversion, relationship/style/numbering tracking
// ---------------------------------------------------------------------------

fn record_revised_references(elem: &OoxmlElement, side: &mut SideSyncState) {
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    match elem.local_name.as_ref() {
        "pStyle" | "rStyle" | "tblStyle" => {
            if let Some(val) = elem.wml_attr("val")
                && !val.is_empty()
            {
                side.used_styles.insert(val.to_owned());
            }
        }
        "numId" => {
            if let Some(val) = elem.wml_attr("val")
                && !val.is_empty()
            {
                side.used_num_ids.insert(val.to_owned());
            }
        }
        "footnoteReference" | "endnoteReference" => {
            if let Some(id) = elem.wml_attr("id")
                && !id.is_empty()
            {
                side.used_note_refs
                    .entry(elem.local_name.as_ref().to_owned())
                    .or_default()
                    .insert(id.to_owned());
            }
        }
        _ => {}
    }
}

pub(crate) fn clone_revised_subtree(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    sync: &mut PackageSyncCtx<'_>,
    src_part: &PartId,
    dst_part: &PartId,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    record_revised_references(elem, sync.side);

    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                let cloned = clone_revised_subtree(ce, builder, sync, src_part, dst_part, alloc)?;
                if is_unmapped_hf_ref(&cloned) {
                    continue;
                }
                children.push(OoxmlNode::Element(cloned));
            }
        }
    }

    let mut attributes = Vec::with_capacity(elem.attributes.len());
    for attr in &elem.attributes {
        if is_rsid_attr(attr) {
            continue;
        }
        if attr.namespace == XmlNamespace::Rels {
            if let Some(mapped) = remap_relationship_id(sync, src_part, dst_part, &attr.value)? {
                attributes.push(OoxmlAttribute::new(
                    XmlNamespace::Rels,
                    Arc::clone(&attr.local_name),
                    attr.prefix.clone(),
                    mapped,
                ));
            }
        } else if attr.namespace == XmlNamespace::Wml {
            let val = if elem.namespace == XmlNamespace::Wml
                && elem.local_name.as_ref() == "numId"
                && attr.local_name.as_ref() == "val"
            {
                sync.side
                    .rev_num_id_remap
                    .get(attr.value.as_ref())
                    .map_or(attr.value.as_ref(), String::as_str)
            } else if elem.namespace == XmlNamespace::Wml
                && matches!(
                    elem.local_name.as_ref(),
                    "footnoteReference" | "endnoteReference"
                )
                && attr.local_name.as_ref() == "id"
            {
                sync.side
                    .note_id_remap
                    .get(&(
                        elem.local_name.as_ref().to_owned(),
                        attr.value.as_ref().to_owned(),
                    ))
                    .map_or(attr.value.as_ref(), String::as_str)
            } else {
                attr.value.as_ref()
            };
            attributes.push(builder.attr(&attr.local_name, val));
        } else {
            attributes.push(attr.clone());
        }
    }

    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let bindings = elem.namespace_bindings().to_vec();

    Ok(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

pub(crate) fn is_unmapped_hf_ref(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "headerReference" | "footerReference"
        )
        && elem.attr(&XmlNamespace::Rels, "id").is_none()
}

fn find_matching_external_rel(
    pkg: &OoxmlPackage,
    dst_part: &PartId,
    rel_type: &str,
    raw_target: &str,
) -> Option<String> {
    pkg.relationships()
        .for_owner(Some(dst_part))
        .iter()
        .find(|r| {
            r.target_mode == TargetMode::External
                && r.rel_type == rel_type
                && r.raw_target == raw_target
        })
        .map(|r| r.id.clone())
}

fn find_or_add_internal_rel(
    pkg: &mut OoxmlPackage,
    dst_part: &PartId,
    rel_type: &str,
    dest_target: &PartId,
) -> Result<String, ReviewError> {
    let rel_target = relative_target_from(dst_part, dest_target);
    if let Some(existing) = pkg
        .relationships()
        .for_owner(Some(dst_part))
        .iter()
        .find(|r| {
            r.target_mode == TargetMode::Internal
                && r.rel_type == rel_type
                && r.raw_target == rel_target
        })
    {
        return Ok(existing.id.clone());
    }
    Ok(add_relationship(
        pkg,
        Some(dst_part),
        rel_type,
        &rel_target,
        TargetMode::Internal,
    )?)
}

pub(crate) fn remap_relationship_id(
    sync: &mut PackageSyncCtx<'_>,
    src_part: &PartId,
    dst_part: &PartId,
    old_rid: &str,
) -> Result<Option<String>, ReviewError> {
    let Some(rel) = sync
        .side
        .rev_flat
        .relationships()
        .find_by_id(Some(src_part), old_rid)
        .cloned()
    else {
        return Ok(None);
    };

    if rel.target_mode == TargetMode::External {
        if let Some(existing_id) =
            find_matching_external_rel(sync.out_pkg, dst_part, &rel.rel_type, &rel.raw_target)
        {
            return Ok(Some(existing_id));
        }
        let added = add_relationship(
            sync.out_pkg,
            Some(dst_part),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(added));
    }

    let Some(target_id) = rel.resolved_target.clone() else {
        return Ok(None);
    };
    if sync.side.rev_flat.raw_part(&target_id).is_some() {
        let dest_target = ensure_non_colliding_raw_target(sync, &target_id)?;
        return Ok(Some(find_or_add_internal_rel(
            sync.out_pkg,
            dst_part,
            &rel.rel_type,
            &dest_target,
        )?));
    }
    if matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(dest_hf) = resolve_or_copy_revised_hf_part(sync, &target_id)?
    {
        return Ok(Some(find_or_add_internal_rel(
            sync.out_pkg,
            dst_part,
            &rel.rel_type,
            &dest_hf,
        )?));
    }
    Ok(None)
}

fn resolve_or_copy_revised_hf_part(
    sync: &mut PackageSyncCtx<'_>,
    src_target: &PartId,
) -> Result<Option<PartId>, ReviewError> {
    if let Some(matched) = sync.side.matched_hf_rev_to_out.get(src_target) {
        return Ok(Some(matched.clone()));
    }
    if let Some(cached) = sync.side.remapped_hf_parts.get(src_target) {
        return Ok(Some(cached.clone()));
    }
    let Some(rev_part) = sync.side.rev_flat.part(src_target).cloned() else {
        return Ok(None);
    };

    let dest_id = pick_free_hf_part_id(sync.out_pkg, src_target)?;
    sync.side
        .remapped_hf_parts
        .insert(src_target.clone(), dest_id.clone());

    let builder = WmlCtx::for_part(&rev_part);
    let mut alloc = NodeIdAllocator::new();
    let cloned_root = clone_revised_subtree(
        &rev_part.root,
        &builder,
        sync,
        src_target,
        &dest_id,
        &mut alloc,
    )?;
    ensure_part(
        sync.out_pkg,
        OoxmlPart {
            part_id: dest_id.clone(),
            content_type: rev_part.content_type,
            root: cloned_root,
        },
    )?;
    Ok(Some(dest_id))
}

fn pick_free_hf_part_id(pkg: &OoxmlPackage, preferred: &PartId) -> Result<PartId, ReviewError> {
    if pkg.part(preferred).is_none() && pkg.raw_part(preferred).is_none() {
        return Ok(preferred.clone());
    }
    let file_name = preferred
        .as_str()
        .rsplit_once('/')
        .map_or(preferred.as_str(), |(_, f)| f);
    for idx in 1usize..10_000 {
        let candidate = PartId::new(format!("word/cmp_hf_{idx}_{file_name}"))?;
        if pkg.part(&candidate).is_none() && pkg.raw_part(&candidate).is_none() {
            return Ok(candidate);
        }
    }
    Err(ReviewError::ResourceLimitExceeded(
        "exhausted header/footer slots during comparison".to_owned(),
    ))
}

fn ensure_non_colliding_raw_target(
    sync: &mut PackageSyncCtx<'_>,
    src_target: &PartId,
) -> Result<PartId, ReviewError> {
    if let Some(cached) = sync.side.remapped_raw_parts.get(src_target) {
        return Ok(cached.clone());
    }
    let Some(raw_slice) = sync.side.rev_flat.raw_part(src_target) else {
        return Err(ReviewError::InvalidInput(format!(
            "missing raw target `{}`",
            src_target.as_str()
        )));
    };
    let ct = sync
        .side
        .rev_flat
        .content_types()
        .resolve(src_target.as_str())
        .unwrap_or("application/octet-stream")
        .to_owned();

    if sync.out_pkg.raw_part(src_target) == Some(raw_slice) {
        sync.side
            .remapped_raw_parts
            .insert(src_target.clone(), src_target.clone());
        return Ok(src_target.clone());
    }
    if sync.out_pkg.raw_part(src_target).is_none() && sync.out_pkg.part(src_target).is_none() {
        let owned = raw_slice.to_vec();
        ensure_raw_part(sync.out_pkg, src_target.clone(), &ct, owned)?;
        sync.side
            .remapped_raw_parts
            .insert(src_target.clone(), src_target.clone());
        return Ok(src_target.clone());
    }

    let file_name = src_target
        .as_str()
        .rsplit_once('/')
        .map_or(src_target.as_str(), |(_, f)| f);
    for idx in 1usize..10_000 {
        let candidate = PartId::new(format!("word/media/cmp_{idx}_{file_name}"))?;
        if sync.out_pkg.raw_part(&candidate) == Some(raw_slice) {
            sync.side
                .remapped_raw_parts
                .insert(src_target.clone(), candidate.clone());
            return Ok(candidate);
        }
        if sync.out_pkg.raw_part(&candidate).is_none() && sync.out_pkg.part(&candidate).is_none() {
            let owned = raw_slice.to_vec();
            ensure_raw_part(sync.out_pkg, candidate.clone(), &ct, owned)?;
            sync.side
                .remapped_raw_parts
                .insert(src_target.clone(), candidate.clone());
            return Ok(candidate);
        }
    }
    Err(ReviewError::ResourceLimitExceeded(
        "exhausted unique media part slots during comparison".to_owned(),
    ))
}

pub(crate) fn relative_target_from(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((dir, _)) => {
            let prefix = format!("{dir}/");
            target
                .as_str()
                .strip_prefix(&prefix)
                .map_or_else(|| format!("/{}", target.as_str()), str::to_owned)
        }
        None => target.as_str().to_owned(),
    }
}

pub(crate) fn clone_orig_to_deleted(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Text
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "t")
    {
        let mut text = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                text.push_str(&t.value);
            }
        }
        return builder.text_elem(alloc.alloc(), alloc.alloc(), true, &text);
    }
    if elem.kind == NodeKind::InstrText
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "instrText")
    {
        let mut text = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                text.push_str(&t.value);
            }
        }
        let mut attrs = Vec::new();
        if text_needs_xml_space_preserve(&text) {
            attrs.push(xml_space_preserve_attr());
        }
        let leaf = OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(text),
        }));
        return builder.generic_wml(alloc.alloc(), "delInstrText", attrs, vec![leaf]);
    }

    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_orig_to_deleted(ce, builder, alloc)),
        })
        .collect();
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();

    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn clone_fresh_ids(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_fresh_ids(ce, alloc)),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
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

fn build_link_key(link: &OoxmlElement, fctx: FingerprintCtx<'_>) -> LinkKey {
    let mut resolved_target = None;
    let mut attrs_sig = Vec::new();
    for attr in &link.attributes {
        if attr.namespace == XmlNamespace::Rels && attr.local_name.as_ref() == "id" {
            resolved_target = Some(canonical_rel_attr_sig(fctx, &attr.value));
            continue;
        }
        if is_rsid_attr(attr) {
            continue;
        }
        attrs_sig.push(format_fingerprint_attr(link, attr, Some(fctx)));
    }
    attrs_sig.sort();
    LinkKey {
        attrs_sig,
        resolved_target,
    }
}

fn push_text_tokens(
    text: &str,
    rpr: &Option<Arc<OoxmlElement>>,
    rpr_sig: &[String],
    link_shell: &Option<Arc<OoxmlElement>>,
    link_key: &Option<LinkKey>,
    out: &mut Vec<InlineToken>,
) {
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let payload = if ch.is_whitespace() {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            TokenPayload::Space(text[start..end].to_owned())
        } else if ch.is_alphanumeric() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            TokenPayload::Word(text[start..end].to_owned())
        } else {
            // Single scalar value: supplementary-plane surrogate pairs (emojis) stay intact.
            TokenPayload::Punct(ch.to_string())
        };
        out.push(InlineToken {
            payload,
            rpr: rpr.clone(),
            rpr_sig: rpr_sig.to_vec(),
            link_shell: link_shell.clone(),
            link_key: link_key.clone(),
        });
    }
}

fn flush_pending_text(
    pending: &mut String,
    rpr: &Option<Arc<OoxmlElement>>,
    rpr_sig: &[String],
    link_shell: &Option<Arc<OoxmlElement>>,
    link_key: &Option<LinkKey>,
    out: &mut Vec<InlineToken>,
) {
    if !pending.is_empty() {
        push_text_tokens(pending, rpr, rpr_sig, link_shell, link_key, out);
        pending.clear();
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

pub(crate) fn tokenize_paragraph(
    para: &OoxmlElement,
    fctx: FingerprintCtx<'_>,
) -> Vec<InlineToken> {
    let mut acc = TokenAccumulator::new(fctx);
    acc.walk_para_children(&para.children, None, None);
    acc.flush();
    acc.tokens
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

pub(crate) fn find_ppr(para: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))
}

pub(crate) fn extract_ppr_sect_pr(ppr: Option<&OoxmlElement>) -> Option<Arc<OoxmlElement>> {
    ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("sectPr"))
            .cloned()
    })
}

fn sect_child_sig(
    ce: &OoxmlElement,
    pkg: &OoxmlPackage,
    owner_part: &PartId,
    hf_alias: Option<&BTreeMap<PartId, PartId>>,
) -> String {
    if ce.namespace == XmlNamespace::Wml
        && matches!(
            ce.local_name.as_ref(),
            "headerReference" | "footerReference"
        )
        && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
        && let Some(rel) = pkg.relationships().find_by_id(Some(owner_part), rid)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        let canonical = hf_alias.and_then(|m| m.get(target)).unwrap_or(target);
        let hf_type = ce.wml_attr("type").unwrap_or("default");
        return format!("hf:{}:{hf_type}:{}", ce.local_name, canonical.as_str());
    }
    elem_fingerprint_with_ctx(
        ce,
        0,
        Some(FingerprintCtx {
            pkg,
            part_id: owner_part,
            hf_alias,
            num_id_remap: None,
            note_id_remap: None,
        }),
    )
}

pub(crate) fn sect_pr_signature(
    sect: &OoxmlElement,
    pkg: &OoxmlPackage,
    owner_part: &PartId,
    hf_alias: Option<&BTreeMap<PartId, PartId>>,
) -> (Vec<String>, Vec<String>) {
    let mut attrs: Vec<String> = sect
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .map(|a| format!("{}|{}={}", a.namespace.as_str(), a.local_name, a.value))
        .collect();
    attrs.sort();
    let mut children: Vec<String> = sect
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| !is_transient_wml_meta(ce, false))
        .map(|ce| sect_child_sig(ce, pkg, owner_part, hf_alias))
        .collect();
    children.sort();
    (attrs, children)
}

pub(crate) fn sect_pr_semantically_equal(
    orig: Option<&OoxmlElement>,
    rev: Option<&OoxmlElement>,
    orig_part: &PartId,
    rev_part: &PartId,
    ctx: &SideCompareCtx<'_>,
) -> bool {
    match (orig, rev) {
        (None, None) => true,
        (Some(o), Some(r)) => {
            sect_pr_signature(o, ctx.out_pkg, orig_part, None)
                == sect_pr_signature(
                    r,
                    &ctx.side.rev_flat,
                    rev_part,
                    Some(&ctx.side.matched_hf_rev_to_out),
                )
        }
        _ => false,
    }
}

fn group_diff_ops_for_emit<'a>(
    ops: &[DiffOp],
    orig_tokens: &'a [InlineToken],
    rev_tokens: &'a [InlineToken],
) -> Vec<Vec<EmittedSpanItem<'a>>> {
    let mut runs: Vec<Vec<EmittedSpanItem<'a>>> = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, j) = ops[idx] {
            let mut eq_group = vec![EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(&orig_tokens[i]),
                rev_tok: Some(&rev_tokens[j]),
            }];
            idx += 1;
            while idx < ops.len() {
                if let DiffOp::Equal(ni, nj) = ops[idx] {
                    eq_group.push(EmittedSpanItem {
                        kind: EmitKind::Equal,
                        orig_tok: Some(&orig_tokens[ni]),
                        rev_tok: Some(&rev_tokens[nj]),
                    });
                    idx += 1;
                } else {
                    break;
                }
            }
            runs.push(eq_group);
            continue;
        }
        let mut dels = Vec::new();
        let mut inss = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => dels.push(EmittedSpanItem {
                    kind: EmitKind::Delete,
                    orig_tok: Some(&orig_tokens[i]),
                    rev_tok: None,
                }),
                DiffOp::Insert(j) => inss.push(EmittedSpanItem {
                    kind: EmitKind::Insert,
                    orig_tok: None,
                    rev_tok: Some(&rev_tokens[j]),
                }),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        if !dels.is_empty() {
            runs.push(dels);
        }
        if !inss.is_empty() {
            runs.push(inss);
        }
    }
    runs
}

pub(crate) struct EmitParaRunCtx<'a> {
    pub(crate) builder: &'a WmlCtx,
    pub(crate) orig_part: &'a PartId,
    pub(crate) rev_part: &'a PartId,
}

fn resolve_token_rpr(
    item: &EmittedSpanItem<'_>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    match item.kind {
        EmitKind::Delete => Ok(item.orig_tok.and_then(|t| t.rpr.as_ref()).map(|r| {
            let clean = clean_prop_children(Some(r), false, alloc);
            emit_ctx
                .builder
                .elem(alloc.alloc(), NodeKind::RunProperties, "rPr", vec![], clean)
        })),
        EmitKind::Insert => {
            let Some(r) = item.rev_tok.and_then(|t| t.rpr.as_ref()) else {
                return Ok(None);
            };
            let mut sync = ctx.sync_ctx();
            let clean_r = clone_revised_subtree(
                r,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?;
            let inner = clean_prop_children(Some(&clean_r), false, alloc);
            Ok((!inner.is_empty()).then(|| {
                emit_ctx
                    .builder
                    .elem(alloc.alloc(), NodeKind::RunProperties, "rPr", vec![], inner)
            }))
        }
        EmitKind::Equal => {
            let orig_rpr = item.orig_tok.and_then(|t| t.rpr.as_deref());
            let rev_rpr = item.rev_tok.and_then(|t| t.rpr.as_deref());
            let input = PropDiffInput {
                local: "rPr",
                orig: orig_rpr,
                rev: rev_rpr,
                live_sect_pr: None,
                src_rev_part: emit_ctx.rev_part,
                dst_part: emit_ctx.orig_part,
            };
            let (rpr, _) = build_diffed_prop_container(&input, emit_ctx.builder, ctx, alloc)?;
            Ok(rpr)
        }
    }
}

pub(crate) fn token_text_slice(tok: &InlineToken) -> Option<&str> {
    match &tok.payload {
        TokenPayload::Word(s) | TokenPayload::Space(s) | TokenPayload::Punct(s) => Some(s.as_str()),
        TokenPayload::RunAtom { .. } | TokenPayload::ParaAtom { .. } => None,
    }
}

pub(crate) fn item_fmt_bucket(
    item: &EmittedSpanItem<'_>,
    compare_formatting: bool,
) -> (Vec<String>, Vec<String>, Option<LinkKey>) {
    let orig_sig = item.orig_tok.map(|t| t.rpr_sig.clone()).unwrap_or_default();
    let rev_sig = if compare_formatting || item.orig_tok.is_none() {
        item.rev_tok.map(|t| t.rpr_sig.clone()).unwrap_or_default()
    } else {
        orig_sig.clone()
    };
    let link = item
        .orig_tok
        .or(item.rev_tok)
        .and_then(|t| t.link_key.clone());
    (orig_sig, rev_sig, link)
}

fn emit_atom_node(
    tok: &InlineToken,
    deleted: bool,
    from_revised: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(bool, Arc<OoxmlElement>), ReviewError> {
    let is_para_atom = matches!(tok.payload, TokenPayload::ParaAtom { .. });
    let elem = match &tok.payload {
        TokenPayload::RunAtom { elem, .. } | TokenPayload::ParaAtom { elem, .. } => elem,
        TokenPayload::Word(_) | TokenPayload::Space(_) | TokenPayload::Punct(_) => {
            unreachable!("only atom payloads reach emit_atom_node")
        }
    };
    let cloned = if deleted {
        clone_orig_to_deleted(elem, emit_ctx.builder, alloc)
    } else if from_revised {
        let mut sync = ctx.sync_ctx();
        clone_revised_subtree(
            elem,
            emit_ctx.builder,
            &mut sync,
            emit_ctx.rev_part,
            emit_ctx.orig_part,
            alloc,
        )?
    } else {
        clone_fresh_ids(elem, alloc)
    };
    Ok((is_para_atom, cloned))
}

fn item_token<'a>(item: &'a EmittedSpanItem<'a>) -> Result<&'a InlineToken, ReviewError> {
    item.orig_tok.or(item.rev_tok).ok_or_else(|| {
        ReviewError::InvalidInput("internal compare invariant: emitted item missing token".into())
    })
}

fn emit_run_segment(
    segment: &[&EmittedSpanItem<'_>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let deleted = segment[0].kind == EmitKind::Delete;
    let from_revised = segment[0].kind == EmitKind::Insert;
    let rep_tok = item_token(segment[0])?;

    if matches!(rep_tok.payload, TokenPayload::ParaAtom { .. }) {
        let mut nodes = Vec::with_capacity(segment.len());
        for item in segment {
            let tok = item_token(item)?;
            let (_, el) = emit_atom_node(tok, deleted, from_revised, emit_ctx, ctx, alloc)?;
            nodes.push(OoxmlNode::Element(el));
        }
        return Ok(nodes);
    }

    let rpr = resolve_token_rpr(segment[0], emit_ctx, ctx, alloc)?;
    let mut run_children = Vec::new();
    if let Some(rp) = rpr
        && !rp.children.is_empty()
    {
        run_children.push(OoxmlNode::Element(rp));
    }

    let mut text_buf = String::new();
    for item in segment {
        let tok = item_token(item)?;
        if let Some(piece) = token_text_slice(tok) {
            text_buf.push_str(piece);
        } else {
            if !text_buf.is_empty() {
                run_children.push(OoxmlNode::Element(emit_ctx.builder.text_elem(
                    alloc.alloc(),
                    alloc.alloc(),
                    deleted,
                    &text_buf,
                )));
                text_buf.clear();
            }
            let (_, atom) = emit_atom_node(tok, deleted, from_revised, emit_ctx, ctx, alloc)?;
            run_children.push(OoxmlNode::Element(atom));
        }
    }
    if !text_buf.is_empty() {
        run_children.push(OoxmlNode::Element(emit_ctx.builder.text_elem(
            alloc.alloc(),
            alloc.alloc(),
            deleted,
            &text_buf,
        )));
    }

    let run = emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), run_children);
    Ok(vec![OoxmlNode::Element(run)])
}

fn opt_arc_elem_ptr_eq(a: Option<&Arc<OoxmlElement>>, b: Option<&Arc<OoxmlElement>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

fn items_share_arc_style(a: &EmittedSpanItem<'_>, b: &EmittedSpanItem<'_>) -> bool {
    opt_arc_elem_ptr_eq(
        a.orig_tok.and_then(|t| t.rpr.as_ref()),
        b.orig_tok.and_then(|t| t.rpr.as_ref()),
    ) && opt_arc_elem_ptr_eq(
        a.rev_tok.and_then(|t| t.rpr.as_ref()),
        b.rev_tok.and_then(|t| t.rpr.as_ref()),
    ) && a.orig_tok.or(a.rev_tok).and_then(|t| t.link_key.as_ref())
        == b.orig_tok.or(b.rev_tok).and_then(|t| t.link_key.as_ref())
}

pub(crate) fn emit_span_nodes(
    span: &[EmittedSpanItem<'_>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < span.len() {
        let first_para_atom = matches!(
            span[idx].orig_tok.or(span[idx].rev_tok).map(|t| &t.payload),
            Some(TokenPayload::ParaAtom { .. })
        );
        let start = idx;
        idx += 1;
        let mut first_bucket = None;
        while idx < span.len() && !first_para_atom {
            let next_para_atom = matches!(
                span[idx].orig_tok.or(span[idx].rev_tok).map(|t| &t.payload),
                Some(TokenPayload::ParaAtom { .. })
            );
            if next_para_atom {
                break;
            }
            if !items_share_arc_style(&span[start], &span[idx]) {
                let first = first_bucket
                    .get_or_insert_with(|| item_fmt_bucket(&span[start], ctx.compare_formatting));
                if item_fmt_bucket(&span[idx], ctx.compare_formatting) != *first {
                    break;
                }
            }
            idx += 1;
        }
        let slice_refs: Vec<&EmittedSpanItem<'_>> = span[start..idx].iter().collect();
        let run_nodes = emit_run_segment(&slice_refs, emit_ctx, ctx, alloc)?;
        let rep = item_token(&span[start])?;
        if let Some(shell) = &rep.link_shell {
            let from_revised = span[start].kind == EmitKind::Insert;
            let link_el = clone_link_shell_with_children(
                shell,
                run_nodes,
                from_revised,
                emit_ctx,
                ctx,
                alloc,
            )?;
            out.push(OoxmlNode::Element(link_el));
        } else {
            out.extend(run_nodes);
        }
    }
    Ok(out)
}

fn clone_link_shell_with_children(
    shell: &OoxmlElement,
    children: Vec<OoxmlNode>,
    from_revised: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut attrs = Vec::with_capacity(shell.attributes.len());
    for a in &shell.attributes {
        if is_rsid_attr(a) {
            continue;
        }
        if a.namespace == XmlNamespace::Rels && from_revised {
            let mut sync = ctx.sync_ctx();
            if let Some(mapped) =
                remap_relationship_id(&mut sync, emit_ctx.rev_part, emit_ctx.orig_part, &a.value)?
            {
                attrs.push(OoxmlAttribute::new(
                    XmlNamespace::Rels,
                    Arc::clone(&a.local_name),
                    a.prefix.clone(),
                    mapped,
                ));
            }
        } else if a.namespace == XmlNamespace::Wml {
            attrs.push(emit_ctx.builder.attr(&a.local_name, a.value.as_ref()));
        } else {
            attrs.push(a.clone());
        }
    }
    Ok(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: shell.kind,
        prefix_tag: emit_ctx.builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::clone(&shell.local_name),
        meta: shell.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

fn paragraph_ops_have_rpr_edit(
    ops: &[DiffOp],
    orig_tokens: &[InlineToken],
    rev_tokens: &[InlineToken],
) -> bool {
    ops.iter().any(|op| {
        if let DiffOp::Equal(i, j) = *op {
            orig_tokens[i].rpr_sig != rev_tokens[j].rpr_sig
        } else {
            false
        }
    })
}

pub(crate) fn wrap_diff_span_nodes(
    span_kind: EmitKind,
    nodes: Vec<OoxmlNode>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    children: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if nodes.is_empty() {
        return Ok(());
    }
    match span_kind {
        EmitKind::Equal => children.extend(nodes),
        EmitKind::Delete | EmitKind::Insert => {
            let rev_id = ctx.alloc_rev_id()?;
            let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
            let (kind, local) = if span_kind == EmitKind::Delete {
                (NodeKind::RevisionDelete, "del")
            } else {
                (NodeKind::RevisionInsert, "ins")
            };
            let el = emit_ctx
                .builder
                .elem(alloc.alloc(), kind, local, attrs, nodes);
            children.push(OoxmlNode::Element(el));
        }
    }
    Ok(())
}

pub(crate) fn diff_paragraph(
    orig_para: &OoxmlElement,
    rev_para: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<ParaDiffResult, ReviewError> {
    let orig_ppr = find_ppr(orig_para).map(Arc::as_ref);
    let rev_ppr = find_ppr(rev_para).map(Arc::as_ref);
    let orig_sect = extract_ppr_sect_pr(orig_ppr);
    let rev_sect = extract_ppr_sect_pr(rev_ppr);
    if !sect_pr_semantically_equal(
        orig_sect.as_deref(),
        rev_sect.as_deref(),
        emit_ctx.orig_part,
        emit_ctx.rev_part,
        ctx,
    ) {
        return Ok(ParaDiffResult::ReplaceWholeBlock);
    }

    let orig_tokens = tokenize_paragraph(orig_para, ctx.orig_fp_ctx(emit_ctx.orig_part));
    let rev_tokens = tokenize_paragraph(rev_para, ctx.rev_fp_ctx(emit_ctx.rev_part));
    if orig_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || rev_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
    {
        return Ok(ParaDiffResult::FallbackWholeBlock);
    }

    let orig_keys: Vec<TokenMatchKey> = orig_tokens.iter().map(InlineToken::match_key).collect();
    let rev_keys: Vec<TokenMatchKey> = rev_tokens.iter().map(InlineToken::match_key).collect();
    let Some(ops) = bounded_myers_diff(&orig_keys, &rev_keys, MAX_DIFF_EDIT_STEPS) else {
        return Ok(ParaDiffResult::FallbackWholeBlock);
    };

    let has_text_edit = ops.iter().any(|op| !matches!(op, DiffOp::Equal(_, _)));
    let has_rpr_edit =
        ctx.compare_formatting && paragraph_ops_have_rpr_edit(&ops, &orig_tokens, &rev_tokens);
    let has_ppr_edit = ctx.compare_formatting
        && !props_equal_with_ctx(
            orig_ppr,
            rev_ppr,
            true,
            Some(ctx.orig_fp_ctx(emit_ctx.orig_part)),
            Some(ctx.rev_fp_ctx(emit_ctx.rev_part)),
        );

    if !has_text_edit && !has_rpr_edit && !has_ppr_edit {
        return Ok(ParaDiffResult::Unchanged(clone_fresh_ids(orig_para, alloc)));
    }

    let (new_ppr, _) = build_diffed_prop_container(
        &PropDiffInput {
            local: "pPr",
            orig: orig_ppr,
            rev: rev_ppr,
            live_sect_pr: orig_sect,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let mut children = Vec::new();
    if let Some(ppr) = new_ppr {
        children.push(OoxmlNode::Element(ppr));
    }
    let runs = group_diff_ops_for_emit(&ops, &orig_tokens, &rev_tokens);
    for span in runs {
        let span_kind = span[0].kind;
        let nodes = emit_span_nodes(&span, emit_ctx, ctx, alloc)?;
        wrap_diff_span_nodes(span_kind, nodes, emit_ctx, ctx, alloc, &mut children)?;
    }

    ctx.stats.modified_paragraphs += 1;
    let para_el = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    );
    Ok(ParaDiffResult::Modified(para_el))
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

fn collect_block_text_tokens(elem: &OoxmlElement, out: &mut BTreeSet<String>, depth: usize) {
    if depth > MAX_RECURSION_DEPTH {
        return;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => {
                for word in t.value.split_whitespace() {
                    if !word.is_empty() {
                        out.insert(word.to_owned());
                    }
                }
            }
            OoxmlNode::Element(ce) => collect_block_text_tokens(ce, out, depth + 1),
        }
    }
}

pub(crate) fn block_kind(elem: &OoxmlElement) -> BlockKind {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        BlockKind::Paragraph
    } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
        BlockKind::Table
    } else {
        BlockKind::Other
    }
}

pub(crate) fn build_comparable_block(
    elem: &Arc<OoxmlElement>,
    table_opaque: bool,
    fctx: FingerprintCtx<'_>,
) -> ComparableBlock {
    let kind = block_kind(elem);
    let fingerprint = if table_opaque && kind == BlockKind::Table {
        "__OPAQUE_TABLE__".to_owned()
    } else {
        elem_fingerprint_with_ctx(elem, 0, Some(fctx))
    };
    let mut text_tokens = BTreeSet::new();
    collect_block_text_tokens(elem, &mut text_tokens, 0);
    ComparableBlock {
        kind,
        fingerprint,
        text_tokens,
        elem: Arc::clone(elem),
    }
}

/// Wraps a whole inserted block (`<w:p>` or `<w:tbl>`) in a block-level `<w:ins>` (`NodeKind::Generic`),
/// matching the M7 `rocx-store` / `rocx-layout` block revision boundary.
pub(crate) fn wrap_inserted_block(
    elem: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let mut sync = ctx.sync_ctx();
    let cloned = clone_revised_subtree(
        elem,
        emit_ctx.builder,
        &mut sync,
        emit_ctx.rev_part,
        emit_ctx.orig_part,
        alloc,
    )?;
    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.inserted_blocks += 1;
    let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let ins = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "ins",
        attrs,
        vec![OoxmlNode::Element(cloned)],
    );
    Ok(OoxmlNode::Element(ins))
}

/// Wraps a whole deleted block (`<w:p>` or `<w:tbl>`) in a block-level `<w:del>` (`NodeKind::Generic`),
/// matching the M7 `rocx-store` / `rocx-layout` block revision boundary.
pub(crate) fn wrap_deleted_block(
    elem: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let deleted = clone_orig_to_deleted(elem, emit_ctx.builder, alloc);
    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.deleted_blocks += 1;
    let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let del = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "del",
        attrs,
        vec![OoxmlNode::Element(deleted)],
    );
    Ok(OoxmlNode::Element(del))
}

fn hunk_pair_score(a: &ComparableBlock, b: &ComparableBlock) -> Option<usize> {
    if a.kind != b.kind || a.kind == BlockKind::Other {
        return None;
    }
    if a.text_tokens.is_empty() && b.text_tokens.is_empty() {
        return Some(1);
    }
    let shared = a.text_tokens.intersection(&b.text_tokens).count();
    (shared > 0).then_some(shared * 100 + 1)
}

fn backtrack_hunk_dp(
    orig: &[&ComparableBlock],
    rev: &[&ComparableBlock],
    dp: &[Vec<usize>],
) -> Vec<(Option<usize>, Option<usize>)> {
    let m = orig.len();
    let n = rev.len();
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if let Some(score) = hunk_pair_score(orig[i], rev[j])
            && dp[i][j] == dp[i + 1][j + 1].saturating_add(score)
        {
            pairs.push((Some(i), Some(j)));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            pairs.push((Some(i), None));
            i += 1;
        } else {
            pairs.push((None, Some(j)));
            j += 1;
        }
    }
    pairs.extend((i..m).map(|oi| (Some(oi), None)));
    pairs.extend((j..n).map(|rj| (None, Some(rj))));
    pairs
}

pub(crate) fn pair_hunk_indices(
    orig: &[&ComparableBlock],
    rev: &[&ComparableBlock],
) -> Vec<(Option<usize>, Option<usize>)> {
    let m = orig.len();
    let n = rev.len();
    if m == 0 {
        return (0..n).map(|j| (None, Some(j))).collect();
    }
    if n == 0 {
        return (0..m).map(|i| (Some(i), None)).collect();
    }
    if m == 1 && n == 1 && orig[0].kind == rev[0].kind && orig[0].kind != BlockKind::Other {
        return vec![(Some(0), Some(0))];
    }
    if m.saturating_mul(n) > MAX_HUNK_DP_CELLS {
        let mut out: Vec<(Option<usize>, Option<usize>)> =
            (0..m).map(|i| (Some(i), None)).collect();
        out.extend((0..n).map(|j| (None, Some(j))));
        return out;
    }

    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let best = dp[i + 1][j].max(dp[i][j + 1]);
            dp[i][j] = match hunk_pair_score(orig[i], rev[j]) {
                Some(score) => best.max(dp[i + 1][j + 1].saturating_add(score)),
                None => best,
            };
        }
    }
    backtrack_hunk_dp(orig, rev, &dp)
}

pub(crate) fn emit_matched_pair(
    orig: &ComparableBlock,
    rev: &ComparableBlock,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    match orig.kind {
        BlockKind::Paragraph => {
            match diff_paragraph(&orig.elem, &rev.elem, emit_ctx, ctx, alloc)? {
                ParaDiffResult::Unchanged(p) | ParaDiffResult::Modified(p) => {
                    Ok(vec![OoxmlNode::Element(p)])
                }
                ParaDiffResult::ReplaceWholeBlock => Ok(vec![
                    wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
                    wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
                ]),
                ParaDiffResult::FallbackWholeBlock => {
                    ctx.stats.fallback_whole_block_diffs += 1;
                    Ok(vec![
                        wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
                        wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
                    ])
                }
            }
        }
        BlockKind::Table => {
            if !ctx.compare_tables {
                return Ok(vec![OoxmlNode::Element(clone_fresh_ids(&orig.elem, alloc))]);
            }
            diff_table(&orig.elem, &rev.elem, emit_ctx, ctx, alloc)
        }
        BlockKind::Other => Ok(vec![
            wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
        ]),
    }
}

fn emit_fallback_middle(
    orig_slice: &[Arc<OoxmlElement>],
    rev_slice: &[Arc<OoxmlElement>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    ctx.stats.fallback_whole_block_diffs += 1;
    for elem in orig_slice {
        if !ctx.compare_tables && block_kind(elem) == BlockKind::Table {
            out.push(OoxmlNode::Element(clone_fresh_ids(elem, alloc)));
        } else {
            out.push(wrap_deleted_block(elem, emit_ctx, ctx, alloc)?);
        }
    }
    if ctx.compare_tables {
        for elem in rev_slice {
            out.push(wrap_inserted_block(elem, emit_ctx, ctx, alloc)?);
        }
    } else {
        for elem in rev_slice {
            if block_kind(elem) != BlockKind::Table {
                out.push(wrap_inserted_block(elem, emit_ctx, ctx, alloc)?);
            }
        }
    }
    Ok(())
}

pub(crate) fn align_block_slices(
    orig_elems: &[Arc<OoxmlElement>],
    rev_elems: &[Arc<OoxmlElement>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    if orig_elems.len() > MAX_COMPARE_BLOCKS || rev_elems.len() > MAX_COMPARE_BLOCKS {
        let mut out = Vec::new();
        emit_fallback_middle(orig_elems, rev_elems, emit_ctx, ctx, alloc, &mut out)?;
        return Ok(out);
    }

    let table_opaque = !ctx.compare_tables;
    let orig_fctx = ctx.orig_fp_ctx(emit_ctx.orig_part);
    let rev_fctx = ctx.rev_fp_ctx(emit_ctx.rev_part);
    let orig_blocks: Vec<ComparableBlock> = orig_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, orig_fctx))
        .collect();
    let rev_blocks: Vec<ComparableBlock> = rev_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, rev_fctx))
        .collect();

    let orig_fps: Vec<&str> = orig_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let rev_fps: Vec<&str> = rev_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let Some(ops) = bounded_myers_diff(&orig_fps, &rev_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_fallback_middle(orig_elems, rev_elems, emit_ctx, ctx, alloc, &mut out)?;
        return Ok(out);
    };

    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, _) = ops[idx] {
            out.push(OoxmlNode::Element(clone_fresh_ids(
                &orig_blocks[i].elem,
                alloc,
            )));
            idx += 1;
            continue;
        }
        let mut orig_hunk: Vec<&ComparableBlock> = Vec::new();
        let mut rev_hunk: Vec<&ComparableBlock> = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => orig_hunk.push(&orig_blocks[i]),
                DiffOp::Insert(j) => rev_hunk.push(&rev_blocks[j]),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        emit_aligned_hunk(&orig_hunk, &rev_hunk, emit_ctx, ctx, alloc, &mut out)?;
    }
    Ok(out)
}

fn emit_aligned_hunk(
    orig_hunk: &[&ComparableBlock],
    rev_hunk: &[&ComparableBlock],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    for (o_idx, r_idx) in pair_hunk_indices(orig_hunk, rev_hunk) {
        match (o_idx, r_idx) {
            (Some(oi), Some(rj)) => {
                out.extend(emit_matched_pair(
                    orig_hunk[oi],
                    rev_hunk[rj],
                    emit_ctx,
                    ctx,
                    alloc,
                )?);
            }
            (Some(oi), None) => {
                if !ctx.compare_tables && orig_hunk[oi].kind == BlockKind::Table {
                    out.push(OoxmlNode::Element(clone_fresh_ids(
                        &orig_hunk[oi].elem,
                        alloc,
                    )));
                } else {
                    out.push(wrap_deleted_block(
                        &orig_hunk[oi].elem,
                        emit_ctx,
                        ctx,
                        alloc,
                    )?);
                }
            }
            (None, Some(rj)) => {
                if !ctx.compare_tables && rev_hunk[rj].kind == BlockKind::Table {
                    continue;
                }
                out.push(wrap_inserted_block(
                    &rev_hunk[rj].elem,
                    emit_ctx,
                    ctx,
                    alloc,
                )?);
            }
            (None, None) => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Table alignment and row/cell revision emission
// ---------------------------------------------------------------------------

pub(crate) struct ParsedTable<'a> {
    pub(crate) tbl_pr: Option<&'a Arc<OoxmlElement>>,
    pub(crate) tbl_grid: Option<&'a Arc<OoxmlElement>>,
    pub(crate) rows: Vec<Arc<OoxmlElement>>,
}

pub(crate) fn parse_table(tbl: &OoxmlElement) -> ParsedTable<'_> {
    let mut tbl_pr = None;
    let mut tbl_grid = None;
    let mut rows = Vec::new();
    for child in &tbl.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::TableProperties || ce.is_wml("tblPr") {
            tbl_pr = Some(ce);
        } else if ce.kind == NodeKind::TableGrid || ce.is_wml("tblGrid") {
            tbl_grid = Some(ce);
        } else if ce.kind == NodeKind::TableRow || ce.is_wml("tr") {
            rows.push(Arc::clone(ce));
        }
    }
    ParsedTable {
        tbl_pr,
        tbl_grid,
        rows,
    }
}

pub(crate) fn row_cells(tr: &OoxmlElement) -> Vec<Arc<OoxmlElement>> {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| ce.kind == NodeKind::TableCell || ce.is_wml("tc"))
        .cloned()
        .collect()
}

pub(crate) fn row_comparable(tr: &Arc<OoxmlElement>, fctx: FingerprintCtx<'_>) -> ComparableBlock {
    let mut text_tokens = BTreeSet::new();
    collect_block_text_tokens(tr, &mut text_tokens, 0);
    ComparableBlock {
        kind: BlockKind::Paragraph,
        fingerprint: elem_fingerprint_with_ctx(tr, 0, Some(fctx)),
        text_tokens,
        elem: Arc::clone(tr),
    }
}

fn wrap_cell_paragraphs_for_row(
    cell: &OoxmlElement,
    rev_id: &str,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut children = Vec::with_capacity(cell.children.len());
    for child in &cell.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("tcPr") {
            let el = if deleted {
                clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                clone_revised_subtree(
                    ce,
                    emit_ctx.builder,
                    &mut sync,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    alloc,
                )?
            };
            children.push(OoxmlNode::Element(el));
            continue;
        }
        if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            children.push(OoxmlNode::Element(wrap_row_paragraph(
                ce, rev_id, deleted, emit_ctx, ctx, alloc,
            )?));
        } else {
            let block = if deleted {
                clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                clone_revised_subtree(
                    ce,
                    emit_ctx.builder,
                    &mut sync,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    alloc,
                )?
            };
            let attrs = emit_ctx.builder.rev_attrs(rev_id, ctx.author, ctx.date);
            let local = if deleted { "del" } else { "ins" };
            let wrap = emit_ctx.builder.generic_wml(
                alloc.alloc(),
                local,
                attrs,
                vec![OoxmlNode::Element(block)],
            );
            children.push(OoxmlNode::Element(wrap));
        }
    }
    Ok(emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children))
}

fn wrap_row_paragraph(
    para: &OoxmlElement,
    rev_id: &str,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut ppr_node = None;
    let mut inline_nodes = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ParagraphProperties || ce.is_wml("pPr") {
            let ppr_clean = if deleted {
                clean_prop_children(Some(ce), false, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                collect_clean_revised_prop_nodes(
                    ce,
                    false,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    emit_ctx.builder,
                    &mut sync,
                    alloc,
                )?
            };
            if !ppr_clean.is_empty() {
                ppr_node = Some(OoxmlNode::Element(emit_ctx.builder.elem(
                    alloc.alloc(),
                    NodeKind::ParagraphProperties,
                    "pPr",
                    Vec::new(),
                    ppr_clean,
                )));
            }
            continue;
        }
        let cloned = if deleted {
            clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
        } else {
            let mut sync = ctx.sync_ctx();
            clone_revised_subtree(
                ce,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?
        };
        inline_nodes.push(OoxmlNode::Element(cloned));
    }

    let mut out = Vec::new();
    if let Some(ppr) = ppr_node {
        out.push(ppr);
    }
    if !inline_nodes.is_empty() {
        let attrs = emit_ctx.builder.rev_attrs(rev_id, ctx.author, ctx.date);
        let (kind, local) = if deleted {
            (NodeKind::RevisionDelete, "del")
        } else {
            (NodeKind::RevisionInsert, "ins")
        };
        let wrapper = emit_ctx
            .builder
            .elem(alloc.alloc(), kind, local, attrs, inline_nodes);
        out.push(OoxmlNode::Element(wrapper));
    }
    Ok(emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::Paragraph, "p", Vec::new(), out))
}

pub(crate) fn build_marked_row(
    tr: &OoxmlElement,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let rev_id = ctx.alloc_rev_id()?;
    let existing_trpr = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let mut trpr_children = match (existing_trpr, deleted) {
        (Some(trpr), false) => {
            let mut sync = ctx.sync_ctx();
            collect_clean_revised_prop_nodes(
                trpr,
                false,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                emit_ctx.builder,
                &mut sync,
                alloc,
            )?
        }
        (orig_opt, _) => clean_prop_children(orig_opt, false, alloc),
    };
    let marker_local = if deleted { "del" } else { "ins" };
    let marker_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let marker =
        emit_ctx
            .builder
            .generic_wml(alloc.alloc(), marker_local, marker_attrs, Vec::new());
    trpr_children.push(OoxmlNode::Element(marker));
    let sorted_trpr = sort_prop_children("trPr", trpr_children);
    let trpr_el = emit_ctx
        .builder
        .generic_wml(alloc.alloc(), "trPr", Vec::new(), sorted_trpr);

    let mut out_children = vec![OoxmlNode::Element(trpr_el)];
    for cell in row_cells(tr) {
        out_children.push(OoxmlNode::Element(wrap_cell_paragraphs_for_row(
            &cell, &rev_id, deleted, emit_ctx, ctx, alloc,
        )?));
    }
    Ok(emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        Vec::new(),
        out_children,
    ))
}

fn diff_matched_cell(
    orig_tc: &OoxmlElement,
    rev_tc: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, bool), ReviewError> {
    let orig_tcpr = orig_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .map(Arc::as_ref);
    let rev_tcpr = rev_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .map(Arc::as_ref);
    let (new_tcpr, tcpr_changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "tcPr",
            orig: orig_tcpr,
            rev: rev_tcpr,
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("tcPr"))
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("tcPr"))
        .cloned()
        .collect();

    let prev_mods = (
        ctx.stats.modified_paragraphs,
        ctx.stats.inserted_blocks,
        ctx.stats.deleted_blocks,
        ctx.stats.formatting_changes,
    );
    let diffed_blocks = align_block_slices(&orig_blocks, &rev_blocks, emit_ctx, ctx, alloc)?;
    let cell_changed = tcpr_changed
        || prev_mods
            != (
                ctx.stats.modified_paragraphs,
                ctx.stats.inserted_blocks,
                ctx.stats.deleted_blocks,
                ctx.stats.formatting_changes,
            );

    let mut children = Vec::new();
    if let Some(tcpr) = new_tcpr {
        children.push(OoxmlNode::Element(tcpr));
    }
    children.extend(diffed_blocks);
    Ok((
        emit_ctx
            .builder
            .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children),
        cell_changed,
    ))
}

pub(crate) fn diff_matched_row(
    orig_tr: &OoxmlElement,
    rev_tr: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool, bool), ReviewError> {
    let orig_cells = row_cells(orig_tr);
    let rev_cells = row_cells(rev_tr);
    if orig_cells.len() != rev_cells.len() {
        let del_row = build_marked_row(orig_tr, true, emit_ctx, ctx, alloc)?;
        let ins_row = build_marked_row(rev_tr, false, emit_ctx, ctx, alloc)?;
        return Ok((
            vec![OoxmlNode::Element(del_row), OoxmlNode::Element(ins_row)],
            true,
            false,
        ));
    }

    let orig_trpr = orig_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let rev_trpr = rev_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let (new_trpr, mut changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "trPr",
            orig: orig_trpr,
            rev: rev_trpr,
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let mut row_children = Vec::new();
    if let Some(trpr) = new_trpr {
        row_children.push(OoxmlNode::Element(trpr));
    }
    for (oc, rc) in orig_cells.iter().zip(rev_cells.iter()) {
        let (cell_el, cell_chg) = diff_matched_cell(oc, rc, emit_ctx, ctx, alloc)?;
        changed |= cell_chg;
        row_children.push(OoxmlNode::Element(cell_el));
    }
    let row_el = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        vec![],
        row_children,
    );
    Ok((vec![OoxmlNode::Element(row_el)], changed, true))
}

fn wml_child_val_usize(parent: &OoxmlElement, local: &str) -> Option<usize> {
    parent
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<usize>().ok())
}

fn row_logical_col_count(tr: &OoxmlElement) -> usize {
    let trpr_span = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map_or(0usize, |trpr| {
            wml_child_val_usize(trpr, "gridBefore")
                .unwrap_or(0)
                .saturating_add(wml_child_val_usize(trpr, "gridAfter").unwrap_or(0))
        });
    let cell_span: usize = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| ce.kind == NodeKind::TableCell || ce.is_wml("tc"))
        .map(|tc| {
            tc.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("tcPr"))
                .and_then(|tcpr| wml_child_val_usize(tcpr, "gridSpan"))
                .unwrap_or(1)
                .max(1)
        })
        .sum();
    trpr_span.saturating_add(cell_span)
}

fn tbl_grid_cols(tbl_grid: Option<&Arc<OoxmlElement>>) -> Vec<Arc<OoxmlElement>> {
    let Some(grid) = tbl_grid else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .cloned()
        .collect()
}

fn row_pair_exceeds_grid(
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[Arc<OoxmlElement>],
    rev_rows: &[Arc<OoxmlElement>],
    grid_cols: usize,
) -> bool {
    if grid_cols == 0 {
        return false;
    }
    row_pairs.iter().any(|&(oi, rj)| match (oi, rj) {
        (Some(i), Some(j)) => {
            row_logical_col_count(&orig_rows[i]) > grid_cols
                || row_logical_col_count(&rev_rows[j]) > grid_cols
        }
        (None, Some(j)) => row_logical_col_count(&rev_rows[j]) > grid_cols,
        (Some(i), None) => row_logical_col_count(&orig_rows[i]) > grid_cols,
        (None, None) => false,
    })
}

pub(crate) fn table_grids_compatible(
    orig_grid: Option<&Arc<OoxmlElement>>,
    rev_grid: Option<&Arc<OoxmlElement>>,
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[Arc<OoxmlElement>],
    rev_rows: &[Arc<OoxmlElement>],
) -> bool {
    if orig_grid.is_some() != rev_grid.is_some() {
        return false;
    }
    let orig_cols = tbl_grid_cols(orig_grid);
    let rev_cols = tbl_grid_cols(rev_grid);
    if orig_cols.len() != rev_cols.len() {
        return false;
    }
    !row_pair_exceeds_grid(row_pairs, orig_rows, rev_rows, orig_cols.len())
}

pub(crate) fn ordered_grid_col_sigs(grid: &OoxmlElement) -> Vec<String> {
    let mut alloc = NodeIdAllocator::new();
    clean_prop_children(Some(grid), false, &mut alloc)
        .iter()
        .map(|n| node_fingerprint(n, 0))
        .collect()
}

pub(crate) fn build_diffed_tbl_grid(
    orig_grid: Option<&Arc<OoxmlElement>>,
    rev_grid: Option<&Arc<OoxmlElement>>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let (Some(og), Some(rg)) = (orig_grid, rev_grid) else {
        return Ok((None, false));
    };
    let grids_equal = ordered_grid_col_sigs(og) == ordered_grid_col_sigs(rg);
    if grids_equal || !ctx.compare_formatting {
        let clean = clean_prop_children(Some(og), false, alloc);
        return Ok((
            Some(emit_ctx.builder.elem(
                alloc.alloc(),
                NodeKind::TableGrid,
                "tblGrid",
                vec![],
                clean,
            )),
            false,
        ));
    }

    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.formatting_changes += 1;
    let orig_snap_children = clean_prop_children(Some(og), false, alloc);
    let orig_snap = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableGrid,
        "tblGrid",
        Vec::new(),
        orig_snap_children,
    );
    let change_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let change_el = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "tblGridChange",
        change_attrs,
        vec![OoxmlNode::Element(orig_snap)],
    );

    let mut rev_children = clean_prop_children(Some(rg), false, alloc);
    rev_children.push(OoxmlNode::Element(change_el));
    Ok((
        Some(emit_ctx.builder.elem(
            alloc.alloc(),
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            rev_children,
        )),
        true,
    ))
}

pub(crate) fn diff_table(
    orig_tbl: &OoxmlElement,
    rev_tbl: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let orig_p = parse_table(orig_tbl);
    let rev_p = parse_table(rev_tbl);
    if orig_p.rows.is_empty() || rev_p.rows.is_empty() {
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }
    if orig_p.rows.len() > MAX_COMPARE_BLOCKS || rev_p.rows.len() > MAX_COMPARE_BLOCKS {
        ctx.stats.fallback_whole_block_diffs += 1;
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }

    let orig_fctx = ctx.orig_fp_ctx(emit_ctx.orig_part);
    let rev_fctx = ctx.rev_fp_ctx(emit_ctx.rev_part);
    let orig_row_blocks: Vec<ComparableBlock> = orig_p
        .rows
        .iter()
        .map(|r| row_comparable(r, orig_fctx))
        .collect();
    let rev_row_blocks: Vec<ComparableBlock> = rev_p
        .rows
        .iter()
        .map(|r| row_comparable(r, rev_fctx))
        .collect();
    let orig_fps: Vec<&str> = orig_row_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();
    let rev_fps: Vec<&str> = rev_row_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();

    let Some(ops) = bounded_myers_diff(&orig_fps, &rev_fps, MAX_DIFF_EDIT_STEPS) else {
        ctx.stats.fallback_whole_block_diffs += 1;
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    };

    let row_pairs = collect_row_pair_plan(&ops, &orig_row_blocks, &rev_row_blocks);
    let has_kept_anchor = row_pairs.iter().any(|(oi, rj)| match (oi, rj) {
        (Some(i), Some(j)) => row_cells(&orig_p.rows[*i]).len() == row_cells(&rev_p.rows[*j]).len(),
        _ => false,
    });
    if !has_kept_anchor
        || !table_grids_compatible(
            orig_p.tbl_grid,
            rev_p.tbl_grid,
            &row_pairs,
            &orig_p.rows,
            &rev_p.rows,
        )
    {
        // Whole-table delete+insert preserves grid column counts and avoids 0-row tables.
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }

    let (new_tblpr, mut tbl_changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "tblPr",
            orig: orig_p.tbl_pr.map(Arc::as_ref),
            rev: rev_p.tbl_pr.map(Arc::as_ref),
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let (new_grid, grid_changed) =
        build_diffed_tbl_grid(orig_p.tbl_grid, rev_p.tbl_grid, emit_ctx, ctx, alloc)?;
    tbl_changed |= grid_changed;

    let mut tbl_children = Vec::new();
    if let Some(tp) = new_tblpr {
        tbl_children.push(OoxmlNode::Element(tp));
    }
    if let Some(grid) = new_grid {
        tbl_children.push(OoxmlNode::Element(grid));
    }
    tbl_changed |= emit_table_row_entries(
        &row_pairs,
        &orig_row_blocks,
        &rev_row_blocks,
        emit_ctx,
        ctx,
        alloc,
        &mut tbl_children,
    )?;

    if tbl_changed {
        ctx.stats.modified_tables += 1;
    }
    let out_tbl = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Table,
        "tbl",
        Vec::new(),
        tbl_children,
    );
    Ok(vec![OoxmlNode::Element(out_tbl)])
}

fn emit_table_row_entries(
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[ComparableBlock],
    rev_rows: &[ComparableBlock],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let mut changed = false;
    for &(oi, rj) in row_pairs {
        match (oi, rj) {
            (Some(i), Some(j)) if orig_rows[i].fingerprint == rev_rows[j].fingerprint => {
                tbl_children.push(OoxmlNode::Element(clone_fresh_ids(
                    &orig_rows[i].elem,
                    alloc,
                )));
            }
            (Some(i), Some(j)) => {
                let (nodes, chg, _) =
                    diff_matched_row(&orig_rows[i].elem, &rev_rows[j].elem, emit_ctx, ctx, alloc)?;
                changed |= chg;
                tbl_children.extend(nodes);
            }
            (Some(i), None) => {
                changed = true;
                tbl_children.push(OoxmlNode::Element(build_marked_row(
                    &orig_rows[i].elem,
                    true,
                    emit_ctx,
                    ctx,
                    alloc,
                )?));
            }
            (None, Some(j)) => {
                changed = true;
                tbl_children.push(OoxmlNode::Element(build_marked_row(
                    &rev_rows[j].elem,
                    false,
                    emit_ctx,
                    ctx,
                    alloc,
                )?));
            }
            (None, None) => {}
        }
    }
    Ok(changed)
}

pub(crate) fn collect_row_pair_plan(
    ops: &[DiffOp],
    orig_rows: &[ComparableBlock],
    rev_rows: &[ComparableBlock],
) -> Vec<(Option<usize>, Option<usize>)> {
    let mut plan = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, j) = ops[idx] {
            plan.push((Some(i), Some(j)));
            idx += 1;
            continue;
        }
        let mut dels = Vec::new();
        let mut inss = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => dels.push(i),
                DiffOp::Insert(j) => inss.push(j),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        let oh: Vec<&ComparableBlock> = dels.iter().map(|&i| &orig_rows[i]).collect();
        let rh: Vec<&ComparableBlock> = inss.iter().map(|&j| &rev_rows[j]).collect();
        for (oi, rj) in pair_hunk_indices(&oh, &rh) {
            plan.push((oi.map(|k| dels[k]), rj.map(|k| inss[k])));
        }
    }
    plan
}

// ---------------------------------------------------------------------------
// Body, Header/Footer, Footnote/Endnote story coordination
// ---------------------------------------------------------------------------

pub(crate) fn merge_root_bindings(
    orig_root: &OoxmlElement,
    rev_root: &OoxmlElement,
) -> OoxmlElement {
    let mut bindings = orig_root.namespace_bindings().to_vec();
    for b in rev_root.namespace_bindings() {
        if !bindings.iter().any(|eb| eb.prefix == b.prefix) {
            bindings.push(b.clone());
        }
    }
    let has_rels = bindings.iter().any(|b| b.namespace == XmlNamespace::Rels);
    if !has_rels && !bindings.iter().any(|b| b.prefix == "r") {
        bindings.push(rocx_store::NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let custom = orig_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    OoxmlElement {
        id: orig_root.id,
        kind: orig_root.kind,
        prefix_tag: orig_root.prefix_tag,
        namespace: orig_root.namespace.clone(),
        local_name: Arc::clone(&orig_root.local_name),
        meta: ElementMeta::from_parts(custom, Arc::from(bindings)),
        attributes: orig_root.attributes.clone(),
        children: orig_root.children.clone(),
    }
}

pub(crate) fn split_story_blocks(
    root: &OoxmlElement,
) -> (Vec<Arc<OoxmlElement>>, Option<Arc<OoxmlElement>>) {
    let mut blocks = Vec::new();
    let mut sect_pr = None;
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            sect_pr = Some(Arc::clone(ce));
        } else {
            blocks.push(Arc::clone(ce));
        }
    }
    (blocks, sect_pr)
}

pub(crate) fn build_body_sect_pr(
    orig_sect_pr: Option<&Arc<OoxmlElement>>,
    rev_sect_pr: Option<&Arc<OoxmlElement>>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    if orig_sect_pr.is_none() && rev_sect_pr.is_none() {
        return Ok(None);
    }
    if sect_pr_semantically_equal(
        orig_sect_pr.map(Arc::as_ref),
        rev_sect_pr.map(Arc::as_ref),
        emit_ctx.orig_part,
        emit_ctx.rev_part,
        ctx,
    ) {
        return Ok(orig_sect_pr.map(|sp| strip_rsid_attrs(sp, alloc)));
    }

    let mut live_attrs = Vec::new();
    let mut live_children = Vec::new();
    if let Some(rev_sp) = rev_sect_pr {
        for attr in &rev_sp.attributes {
            if !is_rsid_attr(attr) && attr.namespace == XmlNamespace::Wml {
                live_attrs.push(emit_ctx.builder.attr(&attr.local_name, attr.value.as_ref()));
            }
        }
        let mut sync = ctx.sync_ctx();
        for child in &rev_sp.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if is_transient_wml_meta(ce, false) {
                continue;
            }
            let cloned = clone_revised_subtree(
                ce,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?;
            if !is_unmapped_hf_ref(&cloned) {
                live_children.push(OoxmlNode::Element(cloned));
            }
        }
    }

    let snap_children: Vec<OoxmlNode> = orig_sect_pr
        .map(|orig_sp| {
            orig_sp
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|ce| !is_transient_wml_meta(ce, false))
                .map(|ce| OoxmlNode::Element(strip_rsid_attrs(ce, alloc)))
                .collect()
        })
        .unwrap_or_default();

    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.formatting_changes += 1;
    let snap_sect =
        emit_ctx
            .builder
            .generic_wml(alloc.alloc(), "sectPr", Vec::new(), snap_children);
    let change_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let change_el = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "sectPrChange",
        change_attrs,
        vec![OoxmlNode::Element(snap_sect)],
    );
    live_children.push(OoxmlNode::Element(change_el));

    Ok(Some(emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "sectPr",
        live_attrs,
        live_children,
    )))
}

fn compare_body_part(ctx: &mut SideCompareCtx<'_>) -> Result<(), ReviewError> {
    let orig_id = ctx.out_pkg.main_part_id().clone();
    let rev_id = ctx.side.rev_flat.main_part_id().clone();
    let orig_part = ctx.out_pkg.main_part().clone();
    let rev_part = ctx.side.rev_flat.main_part().clone();
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();

    let Some(orig_body) = orig_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
    else {
        return Ok(());
    };
    let Some(rev_body) = rev_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
    else {
        return Ok(());
    };

    let (orig_blocks, orig_sect_pr) = split_story_blocks(&orig_body);
    let (rev_blocks, rev_sect_pr) = split_story_blocks(&rev_body);

    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: &orig_id,
        rev_part: &rev_id,
    };
    let mut new_body_children =
        align_block_slices(&orig_blocks, &rev_blocks, &emit_ctx, ctx, &mut alloc)?;
    if let Some(sp) = build_body_sect_pr(
        orig_sect_pr.as_ref(),
        rev_sect_pr.as_ref(),
        &emit_ctx,
        ctx,
        &mut alloc,
    )? {
        new_body_children.push(OoxmlNode::Element(sp));
    }

    let new_body = builder.elem(
        alloc.alloc(),
        NodeKind::Body,
        "body",
        Vec::new(),
        new_body_children,
    );
    let merged_root_base = merge_root_bindings(&orig_part.root, &rev_part.root);
    let mut root_children = Vec::new();
    for child in &orig_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Body || ce.is_wml("body"))
        {
            root_children.push(OoxmlNode::Element(Arc::clone(&new_body)));
        } else if let Some(ce) = child.as_element() {
            root_children.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: root_children.into_boxed_slice(),
        ..merged_root_base
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

fn collect_sect_hf_refs(pkg: &OoxmlPackage) -> BTreeMap<(usize, &'static str, String), PartId> {
    let mut map = BTreeMap::new();
    let main_id = pkg.main_part_id();
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return map;
    };

    let mut sect_idx = 0usize;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let sect_opt = if ce.is_wml("sectPr") {
            Some(ce.as_ref())
        } else if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            find_ppr(ce).and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|x| x.is_wml("sectPr"))
                    .map(Arc::as_ref)
            })
        } else {
            None
        };
        if let Some(sect) = sect_opt {
            record_sect_hf(pkg, main_id, sect, sect_idx, &mut map);
            sect_idx += 1;
        }
    }
    map
}

fn record_sect_hf(
    pkg: &OoxmlPackage,
    main_id: &PartId,
    sect: &OoxmlElement,
    sect_idx: usize,
    out: &mut BTreeMap<(usize, &'static str, String), PartId>,
) {
    for child in &sect.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let tag = match ce.local_name.as_ref() {
            "headerReference" if ce.namespace == XmlNamespace::Wml => "hdr",
            "footerReference" if ce.namespace == XmlNamespace::Wml => "ftr",
            _ => continue,
        };
        let hf_type = ce.wml_attr("type").unwrap_or("default").to_owned();
        if let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
            && let Some(rel) = pkg.relationships().find_by_id(Some(main_id), rid)
            && rel.target_mode == TargetMode::Internal
            && matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
            && let Some(target) = &rel.resolved_target
        {
            out.insert((sect_idx, tag, hf_type), target.clone());
        }
    }
}

pub(crate) fn collect_matched_hf_pairs(
    orig_pkg: &OoxmlPackage,
    rev_flat: &OoxmlPackage,
) -> Vec<(PartId, PartId)> {
    let orig_refs = collect_sect_hf_refs(orig_pkg);
    let rev_refs = collect_sect_hf_refs(rev_flat);
    let mut paired: Vec<(PartId, PartId)> = Vec::new();
    let mut seen_orig = BTreeSet::new();
    let mut seen_rev = BTreeSet::new();

    for (key, orig_pid) in &orig_refs {
        if let Some(rev_pid) = rev_refs.get(key)
            && seen_orig.insert(orig_pid.clone())
        {
            seen_rev.insert(rev_pid.clone());
            paired.push((orig_pid.clone(), rev_pid.clone()));
        }
    }

    for part in orig_pkg.parts().values() {
        if (part.root.is_wml("hdr") || part.root.is_wml("ftr"))
            && !seen_orig.contains(&part.part_id)
            && !seen_rev.contains(&part.part_id)
            && rev_flat.part(&part.part_id).is_some()
        {
            paired.push((part.part_id.clone(), part.part_id.clone()));
        }
    }

    paired
}

fn compare_flat_story_part(
    orig_pid: &PartId,
    rev_pid: &PartId,
    ctx: &mut SideCompareCtx<'_>,
) -> Result<(), ReviewError> {
    let Some(orig_part) = ctx.out_pkg.part(orig_pid).cloned() else {
        return Ok(());
    };
    let Some(rev_part) = ctx.side.rev_flat.part(rev_pid).cloned() else {
        return Ok(());
    };
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();
    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: orig_pid,
        rev_part: rev_pid,
    };
    let new_children = align_block_slices(&orig_blocks, &rev_blocks, &emit_ctx, ctx, &mut alloc)?;
    let merged_root = merge_root_bindings(&orig_part.root, &rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: new_children.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(crate) fn find_notes_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(default_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

pub(crate) fn is_separator_note(note: &OoxmlElement) -> bool {
    if let Some(t) = note.wml_attr("type")
        && matches!(t, "separator" | "continuationSeparator")
    {
        return true;
    }
    note.wml_attr("id")
        .and_then(|s| s.parse::<i64>().ok())
        .is_some_and(|n| n <= 0)
}

fn compare_matched_notes(ctx: &mut SideCompareCtx<'_>) -> Result<(), ReviewError> {
    compare_notes_kind(REL_TYPE_FOOTNOTES, "word/footnotes.xml", ctx)?;
    compare_notes_kind(REL_TYPE_ENDNOTES, "word/endnotes.xml", ctx)?;
    Ok(())
}

pub(crate) fn index_notes_by_id(
    part: &OoxmlPart,
) -> (BTreeMap<String, Arc<OoxmlElement>>, Vec<Arc<OoxmlElement>>) {
    let mut by_id = BTreeMap::new();
    let mut separators = Vec::new();
    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind != NodeKind::Note {
            continue;
        }
        if is_separator_note(ce) {
            separators.push(Arc::clone(ce));
        } else if let Some(id) = ce.wml_attr("id") {
            by_id.insert(id.to_owned(), Arc::clone(ce));
        }
    }
    (by_id, separators)
}

pub(crate) fn match_non_separator_note<'a>(
    elem: &OoxmlElement,
    by_id: &'a BTreeMap<String, Arc<OoxmlElement>>,
) -> Option<&'a Arc<OoxmlElement>> {
    if elem.kind != NodeKind::Note || is_separator_note(elem) {
        return None;
    }
    elem.wml_attr("id").and_then(|id| by_id.get(id))
}

fn diff_single_note(
    orig_note: &OoxmlElement,
    rev_note: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_note
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_note
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let diffed = align_block_slices(&orig_blocks, &rev_blocks, emit_ctx, ctx, alloc)?;
    let attrs: Vec<OoxmlAttribute> = orig_note
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    Ok(emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        &orig_note.local_name,
        attrs,
        diffed,
    ))
}

fn compare_notes_kind(
    rel_type: &str,
    default_path: &str,
    ctx: &mut SideCompareCtx<'_>,
) -> Result<(), ReviewError> {
    let Some(orig_pid) = find_notes_part_id(ctx.out_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(rev_pid) = find_notes_part_id(&ctx.side.rev_flat, rel_type, default_path) else {
        return Ok(());
    };
    let Some(orig_part) = ctx.out_pkg.part(&orig_pid).cloned() else {
        return Ok(());
    };
    let Some(rev_part) = ctx.side.rev_flat.part(&rev_pid).cloned() else {
        return Ok(());
    };

    let (rev_by_id, _) = index_notes_by_id(&rev_part);
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();
    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: &orig_pid,
        rev_part: &rev_pid,
    };

    let mut out_notes = Vec::with_capacity(orig_part.root.children.len());
    for child in &orig_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if let Some(rev_note) = match_non_separator_note(ce, &rev_by_id) {
            out_notes.push(OoxmlNode::Element(diff_single_note(
                ce, rev_note, &emit_ctx, ctx, &mut alloc,
            )?));
        } else {
            out_notes.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }

    let merged_root = merge_root_bindings(&orig_part.root, &rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: out_notes.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Style, numbering, and note dependency syncing
// ---------------------------------------------------------------------------

pub(crate) fn sync_styles_from_revised(sync: &mut PackageSyncCtx<'_>) -> Result<(), ReviewError> {
    if sync.side.used_styles.is_empty() {
        return Ok(());
    }
    let rev_styles_id = match rocx_store::styles_part_id(&sync.side.rev_flat) {
        Some(id) => id,
        None => return Ok(()),
    };
    let Some(rev_styles) = sync.side.rev_flat.part(&rev_styles_id) else {
        return Ok(());
    };
    let defined_in_rev: BTreeSet<String> = rev_styles
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("style"))
        .filter_map(|e| e.wml_attr("styleId").map(str::to_owned))
        .collect();
    let existing_in_out: BTreeSet<String> = rocx_store::styles_part_id(sync.out_pkg)
        .and_then(|id| sync.out_pkg.part(&id))
        .map(|p| {
            p.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("style"))
                .filter_map(|e| e.wml_attr("styleId").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let needed: Vec<String> = sync
        .side
        .used_styles
        .iter()
        .filter(|id| defined_in_rev.contains(*id) && !existing_in_out.contains(*id))
        .cloned()
        .collect();
    if needed.is_empty() {
        return Ok(());
    }
    let report = import_styles_from_template(
        sync.out_pkg,
        &sync.side.rev_flat,
        Some(&needed),
        false,
        false,
    )?;
    if !report.imported_style_ids.is_empty() {
        remap_imported_style_num_ids(sync, &report.imported_style_ids)?;
    }
    Ok(())
}

fn rewrite_imported_style_num_ids(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    side: &mut SideSyncState,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut changed = false;
    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => children.push(child.clone()),
            OoxmlNode::Element(ce) => {
                if let Some(next_ce) = rewrite_imported_style_num_ids(ce, builder, side, alloc) {
                    changed = true;
                    children.push(OoxmlNode::Element(next_ce));
                } else {
                    children.push(child.clone());
                }
            }
        }
    }

    let mut next_attrs = None;
    if elem.namespace == XmlNamespace::Wml
        && elem.local_name.as_ref() == "numId"
        && let Some(val) = elem.wml_attr("val")
        && !val.is_empty()
    {
        side.used_num_ids.insert(val.to_owned());
        if let Some(mapped) = side.rev_num_id_remap.get(val).cloned()
            && mapped != val
        {
            let attrs: Vec<OoxmlAttribute> = elem
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val" {
                        builder.attr("val", mapped.as_str())
                    } else {
                        a.clone()
                    }
                })
                .collect();
            next_attrs = Some(attrs);
            changed = true;
        }
    }

    if !changed {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: next_attrs
            .map(Vec::into_boxed_slice)
            .unwrap_or_else(|| elem.attributes.clone()),
        children: children.into_boxed_slice(),
    }))
}

fn remap_imported_style_num_ids(
    sync: &mut PackageSyncCtx<'_>,
    imported_ids: &[String],
) -> Result<(), ReviewError> {
    let Some(styles_id) = rocx_store::styles_part_id(sync.out_pkg) else {
        return Ok(());
    };
    let Some(styles_part) = sync.out_pkg.part(&styles_id).cloned() else {
        return Ok(());
    };
    let imported_set: BTreeSet<&str> = imported_ids.iter().map(String::as_str).collect();
    let builder = WmlCtx::for_part(&styles_part);
    let mut alloc = NodeIdAllocator::from_part(&styles_part);
    let mut any_changed = false;
    let mut next_children = Vec::with_capacity(styles_part.root.children.len());

    for child in &styles_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.is_wml("style")
            && ce
                .wml_attr("styleId")
                .is_some_and(|sid| imported_set.contains(sid))
            && let Some(rewritten) =
                rewrite_imported_style_num_ids(ce, &builder, sync.side, &mut alloc)
        {
            any_changed = true;
            next_children.push(OoxmlNode::Element(rewritten));
            continue;
        }
        next_children.push(child.clone());
    }

    if any_changed {
        ensure_part(
            sync.out_pkg,
            OoxmlPart {
                part_id: styles_part.part_id.clone(),
                content_type: styles_part.content_type.clone(),
                root: styles_part.root.with_children(next_children),
            },
        )?;
    }
    Ok(())
}

pub(crate) fn find_numbering_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new("word/numbering.xml")
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

fn abstract_num_semantic_sig(abs_el: &OoxmlElement) -> String {
    let mut attrs: Vec<String> = abs_el
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "abstractNumId"))
        .map(|a| format!("{}|{}={}", a.namespace.as_str(), a.local_name, a.value))
        .collect();
    attrs.sort();
    let mut children: Vec<String> = abs_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| !is_transient_wml_meta(c, false))
        .filter(|c| {
            !(c.namespace == XmlNamespace::Wml && matches!(c.local_name.as_ref(), "nsid" | "tmpl"))
        })
        .map(|c| elem_fingerprint_with_ctx(c, 0, None))
        .collect();
    children.sort();
    format!(
        "attrs:[{}]|children:[{}]",
        attrs.join(","),
        children.join("|")
    )
}

pub(crate) fn semantic_numbering_def_sig(
    num_el: &OoxmlElement,
    abstracts: &BTreeMap<String, Arc<OoxmlElement>>,
) -> String {
    let abs_ref = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("abstractNumId"))
        .and_then(|c| c.wml_attr("val"));
    let abs_sig = match abs_ref.and_then(|aid| abstracts.get(aid)) {
        Some(abs_el) => abstract_num_semantic_sig(abs_el),
        None => format!("missing:{abs_ref:?}"),
    };
    let mut overrides: Vec<String> = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| !c.is_wml("abstractNumId") && !is_transient_wml_meta(c, false))
        .map(|c| elem_fingerprint_with_ctx(c, 0, None))
        .collect();
    overrides.sort();
    format!("abs:({abs_sig})|ov:[{}]", overrides.join(","))
}

pub(crate) fn alloc_free_num_id(used: &BTreeSet<String>) -> String {
    let mut next = used
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        .max(0)
        .saturating_add(1);
    while used.contains(&next.to_string()) {
        next = next.saturating_add(1);
    }
    next.to_string()
}

fn build_rev_num_id_remap(
    orig_pkg: &OoxmlPackage,
    rev_flat: &OoxmlPackage,
) -> BTreeMap<String, String> {
    let mut remap = BTreeMap::new();
    let Some(orig_pid) = find_numbering_part_id(orig_pkg) else {
        return remap;
    };
    let Some(orig_part) = orig_pkg.part(&orig_pid) else {
        return remap;
    };
    let Some(rev_pid) = find_numbering_part_id(rev_flat) else {
        return remap;
    };
    let Some(rev_part) = rev_flat.part(&rev_pid) else {
        return remap;
    };

    let (orig_nums, orig_abstracts) = index_numbering_defs(orig_part);
    let (rev_nums, rev_abstracts) = index_numbering_defs(rev_part);
    let mut reserved: BTreeSet<String> = orig_nums.keys().cloned().collect();
    reserved.extend(rev_nums.keys().cloned());

    for (rev_nid, rev_num_el) in &rev_nums {
        if let Some(orig_num_el) = orig_nums.get(rev_nid)
            && semantic_numbering_def_sig(orig_num_el, &orig_abstracts)
                != semantic_numbering_def_sig(rev_num_el, &rev_abstracts)
        {
            let fresh = alloc_free_num_id(&reserved);
            reserved.insert(fresh.clone());
            remap.insert(rev_nid.clone(), fresh);
        }
    }
    remap
}

fn collect_numbering_style_refs(elem: &OoxmlElement, out: &mut BTreeSet<String>, depth: usize) {
    if depth > MAX_RECURSION_DEPTH {
        return;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pStyle" | "numStyleLink" | "styleLink"
        )
        && let Some(val) = elem.wml_attr("val")
        && !val.is_empty()
    {
        out.insert(val.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_numbering_style_refs(ce, out, depth + 1);
        }
    }
}

pub(crate) fn sync_numbering_from_revised(
    sync: &mut PackageSyncCtx<'_>,
) -> Result<(), ReviewError> {
    if sync.side.used_num_ids.is_empty() {
        return Ok(());
    }
    let Some(rev_num_id) = find_numbering_part_id(&sync.side.rev_flat) else {
        return Ok(());
    };
    let Some(rev_num_part) = sync.side.rev_flat.part(&rev_num_id).cloned() else {
        return Ok(());
    };
    let (rev_nums, rev_abstracts) = index_numbering_defs(&rev_num_part);
    let needed_rev_ids: Vec<String> = sync
        .side
        .used_num_ids
        .iter()
        .filter(|id| rev_nums.contains_key(*id))
        .cloned()
        .collect();
    if needed_rev_ids.is_empty() {
        return Ok(());
    }

    let out_num_id = ensure_out_numbering_part(sync.out_pkg)?;
    let Some(out_num_part) = sync.out_pkg.part(&out_num_id).cloned() else {
        return Ok(());
    };
    if let Some((updated, referenced_styles)) = merge_missing_numbering_defs(
        &out_num_part,
        &needed_rev_ids,
        &sync.side.rev_num_id_remap,
        &rev_nums,
        &rev_abstracts,
    ) {
        sync.side.used_styles.extend(referenced_styles);
        ensure_part(sync.out_pkg, updated)?;
    }
    Ok(())
}

pub(crate) fn index_numbering_defs(
    part: &OoxmlPart,
) -> (
    BTreeMap<String, Arc<OoxmlElement>>,
    BTreeMap<String, Arc<OoxmlElement>>,
) {
    let mut nums = BTreeMap::new();
    let mut abstracts = BTreeMap::new();
    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("num")
            && let Some(nid) = ce.wml_attr("numId")
        {
            nums.insert(nid.to_owned(), Arc::clone(ce));
        } else if ce.is_wml("abstractNum")
            && let Some(aid) = ce.wml_attr("abstractNumId")
        {
            abstracts.insert(aid.to_owned(), Arc::clone(ce));
        }
    }
    (nums, abstracts)
}

fn ensure_out_numbering_part(pkg: &mut OoxmlPackage) -> Result<PartId, ReviewError> {
    if let Some(id) = find_numbering_part_id(pkg) {
        return Ok(id);
    }
    let pid = PartId::new("word/numbering.xml")?;
    let root = Arc::new(OoxmlElement {
        id: rocx_contracts::NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("numbering"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![rocx_store::NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: pid.clone(),
            content_type: CONTENT_TYPE_NUMBERING.to_owned(),
            root,
        },
    )?;
    let main_id = pkg.main_part_id().clone();
    let target = relative_target_from(&main_id, &pid);
    add_relationship(
        pkg,
        Some(&main_id),
        REL_TYPE_NUMBERING,
        &target,
        TargetMode::Internal,
    )?;
    Ok(pid)
}

fn alloc_free_abstract_id(used: &BTreeSet<String>) -> String {
    let mut next = used
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    while used.contains(&next.to_string()) {
        next = next.saturating_add(1);
    }
    next.to_string()
}

pub(crate) fn clone_with_rebound_attr(
    elem: &OoxmlElement,
    target_child_local: Option<&str>,
    attr_local: &str,
    new_val: &str,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let base = clone_fresh_ids(elem, alloc);
    match target_child_local {
        None => {
            let attrs: Vec<OoxmlAttribute> = base
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == attr_local {
                        OoxmlAttribute::wml(attr_local, new_val)
                    } else {
                        a.clone()
                    }
                })
                .collect();
            base.with_attributes(attrs)
        }
        Some(child_local) => {
            let children: Vec<OoxmlNode> = base
                .children
                .iter()
                .map(|c| match c.as_element() {
                    Some(ce) if ce.is_wml(child_local) => {
                        let attrs: Vec<OoxmlAttribute> = ce
                            .attributes
                            .iter()
                            .map(|a| {
                                if a.namespace == XmlNamespace::Wml
                                    && a.local_name.as_ref() == attr_local
                                {
                                    OoxmlAttribute::wml(attr_local, new_val)
                                } else {
                                    a.clone()
                                }
                            })
                            .collect();
                        OoxmlNode::Element(ce.with_attributes(attrs))
                    }
                    _ => c.clone(),
                })
                .collect();
            base.with_children(children)
        }
    }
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

fn insert_single_numbering_def(
    target_nid: &str,
    num_el: &OoxmlElement,
    state: &mut NumberingMergeState<'_>,
) {
    collect_numbering_style_refs(num_el, &mut state.referenced_styles, 0);
    let abs_ref = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("abstractNumId"))
        .and_then(|c| c.wml_attr("val"));

    let mut rebound_abs_id = None;
    if let Some(aref) = abs_ref {
        if let Some(already) = state.imported_abstracts.get(aref) {
            if already != aref {
                rebound_abs_id = Some(already.clone());
            }
        } else if let Some(abs_el) = state.rev_abstracts.get(aref) {
            collect_numbering_style_refs(abs_el, &mut state.referenced_styles, 0);
            let target_abs = if state.existing_abstracts.contains(aref) {
                alloc_free_abstract_id(&state.existing_abstracts)
            } else {
                aref.to_owned()
            };
            let cloned_abs = clone_with_rebound_attr(
                abs_el,
                None,
                "abstractNumId",
                &target_abs,
                &mut state.alloc,
            );
            state.existing_abstracts.insert(target_abs.clone());
            state
                .imported_abstracts
                .insert(aref.to_owned(), target_abs.clone());
            state.abstracts_vec.push(OoxmlNode::Element(cloned_abs));
            if target_abs != aref {
                rebound_abs_id = Some(target_abs);
            }
        }
    }

    let num_with_id = if num_el.wml_attr("numId") == Some(target_nid) {
        Arc::new(num_el.clone())
    } else {
        clone_with_rebound_attr(num_el, None, "numId", target_nid, &mut state.alloc)
    };
    let cloned_num = match rebound_abs_id {
        Some(ref new_abs) => clone_with_rebound_attr(
            &num_with_id,
            Some("abstractNumId"),
            "val",
            new_abs,
            &mut state.alloc,
        ),
        None => clone_fresh_ids(&num_with_id, &mut state.alloc),
    };
    state.existing_nums.insert(target_nid.to_owned());
    state.nums_vec.push(OoxmlNode::Element(cloned_num));
    state.changed = true;
}

fn merge_missing_numbering_defs(
    out_num_part: &OoxmlPart,
    needed_rev_ids: &[String],
    rev_num_id_remap: &BTreeMap<String, String>,
    rev_nums: &BTreeMap<String, Arc<OoxmlElement>>,
    rev_abstracts: &BTreeMap<String, Arc<OoxmlElement>>,
) -> Option<(OoxmlPart, BTreeSet<String>)> {
    let (existing_nums_map, existing_abstracts_map) = index_numbering_defs(out_num_part);
    let mut state = NumberingMergeState {
        existing_nums: existing_nums_map.keys().cloned().collect(),
        existing_abstracts: existing_abstracts_map.keys().cloned().collect(),
        imported_abstracts: BTreeMap::new(),
        referenced_styles: BTreeSet::new(),
        abstracts_vec: Vec::new(),
        nums_vec: Vec::new(),
        tail_vec: Vec::new(),
        rev_abstracts,
        alloc: NodeIdAllocator::from_part(out_num_part),
        changed: false,
    };

    for child in &out_num_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("abstractNum") {
            state.abstracts_vec.push(child.clone());
        } else if ce.is_wml("num") {
            state.nums_vec.push(child.clone());
        } else {
            state.tail_vec.push(child.clone());
        }
    }

    for rev_nid in needed_rev_ids {
        let target_nid = rev_num_id_remap
            .get(rev_nid)
            .map_or(rev_nid.as_str(), String::as_str);
        if !state.existing_nums.contains(target_nid)
            && let Some(num_el) = rev_nums.get(rev_nid)
        {
            insert_single_numbering_def(target_nid, num_el, &mut state);
        }
    }

    if !state.changed {
        return None;
    }
    let mut all_children =
        Vec::with_capacity(state.abstracts_vec.len() + state.nums_vec.len() + state.tail_vec.len());
    all_children.extend(state.abstracts_vec);
    all_children.extend(state.nums_vec);
    all_children.extend(state.tail_vec);
    Some((
        OoxmlPart {
            part_id: out_num_part.part_id.clone(),
            content_type: out_num_part.content_type.clone(),
            root: out_num_part.root.with_children(all_children),
        },
        state.referenced_styles,
    ))
}

struct NotesSyncSpec<'a> {
    ref_local: &'a str,
    rel_type: &'a str,
    default_path: &'a str,
    content_type: &'a str,
    root_local: &'a str,
}

fn ensure_notes_part_for_sync(
    pkg: &mut OoxmlPackage,
    spec: &NotesSyncSpec<'_>,
) -> Result<(PartId, bool), ReviewError> {
    if let Some(pid) = find_notes_part_id(pkg, spec.rel_type, spec.default_path) {
        return Ok((pid, false));
    }
    let pid = PartId::new(spec.default_path)?;
    let root_kind = if spec.root_local == "footnotes" {
        NodeKind::Footnotes
    } else {
        NodeKind::Endnotes
    };
    let root = Arc::new(OoxmlElement {
        id: rocx_contracts::NodeId(1),
        kind: root_kind,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(spec.root_local),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![rocx_store::NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: pid.clone(),
            content_type: spec.content_type.to_owned(),
            root,
        },
    )?;
    let main_id = pkg.main_part_id().clone();
    let target = relative_target_from(&main_id, &pid);
    add_relationship(
        pkg,
        Some(&main_id),
        spec.rel_type,
        &target,
        TargetMode::Internal,
    )?;
    Ok((pid, true))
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

fn sync_notes_kind(
    sync: &mut PackageSyncCtx<'_>,
    spec: &NotesSyncSpec<'_>,
) -> Result<(), ReviewError> {
    let Some(needed_ids) = sync.side.used_note_refs.get(spec.ref_local).cloned() else {
        return Ok(());
    };
    let Some(rev_pid) = find_notes_part_id(&sync.side.rev_flat, spec.rel_type, spec.default_path)
    else {
        return Ok(());
    };
    let Some(rev_part) = sync.side.rev_flat.part(&rev_pid).cloned() else {
        return Ok(());
    };
    let (rev_notes, rev_separators) = index_notes_by_id(&rev_part);
    if needed_ids.iter().all(|id| !rev_notes.contains_key(id)) {
        return Ok(());
    }

    let (out_pid, created) = ensure_notes_part_for_sync(sync.out_pkg, spec)?;
    let Some(out_part) = sync.out_pkg.part(&out_pid).cloned() else {
        return Ok(());
    };
    let input = NoteSyncInput {
        ref_local: spec.ref_local,
        rev_pid: &rev_pid,
        rev_part: &rev_part,
        created,
        needed_ids: &needed_ids,
        rev_notes: &rev_notes,
        rev_separators: &rev_separators,
    };
    if let Some(updated) = merge_notes_into_part(sync, &out_part, &input)? {
        ensure_part(sync.out_pkg, updated)?;
    }
    Ok(())
}

fn merge_notes_into_part(
    sync: &mut PackageSyncCtx<'_>,
    out_part: &OoxmlPart,
    input: &NoteSyncInput<'_>,
) -> Result<Option<OoxmlPart>, ReviewError> {
    let existing_ids: BTreeSet<String> = out_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter_map(|e| e.wml_attr("id").map(str::to_owned))
        .collect();
    let builder = WmlCtx::for_part(out_part);
    let mut alloc = NodeIdAllocator::from_part(out_part);
    let mut next_children = out_part.root.children.to_vec();
    let mut changed = false;

    if input.created {
        for sep in input.rev_separators {
            let cloned = clone_revised_subtree(
                sep,
                &builder,
                sync,
                input.rev_pid,
                &out_part.part_id,
                &mut alloc,
            )?;
            next_children.push(OoxmlNode::Element(cloned));
            changed = true;
        }
    }
    for id in input.needed_ids {
        let target_id = sync
            .side
            .note_id_remap
            .get(&(input.ref_local.to_owned(), id.clone()))
            .cloned()
            .unwrap_or_else(|| id.clone());
        if !existing_ids.contains(&target_id)
            && let Some(note_el) = input.rev_notes.get(id)
        {
            let mut cloned = clone_revised_subtree(
                note_el,
                &builder,
                sync,
                input.rev_pid,
                &out_part.part_id,
                &mut alloc,
            )?;
            if target_id != *id {
                cloned = clone_with_rebound_attr(&cloned, None, "id", &target_id, &mut alloc);
            }
            next_children.push(OoxmlNode::Element(cloned));
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let merged_root = merge_root_bindings(&out_part.root, &input.rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: next_children.into_boxed_slice(),
        ..merged_root
    });
    Ok(Some(OoxmlPart {
        part_id: out_part.part_id.clone(),
        content_type: out_part.content_type.clone(),
        root: updated_root,
    }))
}

pub(crate) fn sync_referenced_notes(sync: &mut PackageSyncCtx<'_>) -> Result<(), ReviewError> {
    for spec in [
        NotesSyncSpec {
            ref_local: "footnoteReference",
            rel_type: REL_TYPE_FOOTNOTES,
            default_path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            root_local: "footnotes",
        },
        NotesSyncSpec {
            ref_local: "endnoteReference",
            rel_type: REL_TYPE_ENDNOTES,
            default_path: "word/endnotes.xml",
            content_type: CONTENT_TYPE_ENDNOTES,
            root_local: "endnotes",
        },
    ] {
        sync_notes_kind(sync, &spec)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{AuthorIdentity, MarkupFilter, PartId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER,
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode,
        OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore,
        WML_NS, XmlNamespace, project_final_paragraph_text, read_tracking_settings,
        validate_package_invariants, write_zip_deterministic,
    };

    use super::{CompareOptions, CompareStats, compare_packages};
    use crate::inventory::RevisionInventory;
    use crate::limits::MAX_COMPARE_TOKENS_PER_PARA;
    use crate::resolve::{accept_all_filtered, reject_all_filtered};

    #[derive(Default)]
    struct TestPkgParts<'a> {
        body_xml: &'a str,
        settings_xml: &'a str,
        header_xml: Option<&'a str>,
        footer_xml: Option<&'a str>,
        footnotes_xml: Option<&'a str>,
        endnotes_xml: Option<&'a str>,
        styles_extra: &'a str,
        doc_rels_extra: &'a str,
        extra_raw_parts: &'a [(&'a str, &'a str, &'a [u8])],
    }

    fn build_test_pkg(spec: &TestPkgParts<'_>) -> OoxmlPackage {
        let mut ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        let mut doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
        );
        doc_rels.push_str(spec.doc_rels_extra);
        let mut extra_entries: Vec<(String, Vec<u8>)> = Vec::new();
        for (path, mime, bytes) in spec.extra_raw_parts {
            let trimmed = path.trim_start_matches('/');
            ct.push_str(&format!(
                r#"<Override PartName="/{trimmed}" ContentType="{mime}"/>"#
            ));
            extra_entries.push((trimmed.to_owned(), bytes.to_vec()));
        }
        let mut sect_refs = String::new();

        if let Some(hdr) = spec.header_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdHdr1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
            ));
            sect_refs.push_str(r#"<w:headerReference w:type="default" r:id="rIdHdr1"/>"#);
            extra_entries.push(("word/header1.xml".to_owned(), hdr.as_bytes().to_vec()));
        }
        if let Some(ftr) = spec.footer_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdFtr1" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/>"#
            ));
            sect_refs.push_str(r#"<w:footerReference w:type="default" r:id="rIdFtr1"/>"#);
            extra_entries.push(("word/footer1.xml".to_owned(), ftr.as_bytes().to_vec()));
        }
        if let Some(fn_xml) = spec.footnotes_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
            ));
            extra_entries.push(("word/footnotes.xml".to_owned(), fn_xml.as_bytes().to_vec()));
        }
        if let Some(en_xml) = spec.endnotes_xml {
            ct.push_str(&format!(
                r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/>"#
            ));
            extra_entries.push(("word/endnotes.xml".to_owned(), en_xml.as_bytes().to_vec()));
        }

        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{}<w:sectPr>{sect_refs}<w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
            spec.body_xml
        );
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>{}</w:styles>"#,
            spec.styles_extra
        );
        let settings = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}">{}</w:settings>"#,
            spec.settings_xml
        );

        let mut owned: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels.into_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.into_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.into_bytes()),
            ("word/styles.xml".to_owned(), styles.into_bytes()),
            ("word/settings.xml".to_owned(), settings.into_bytes()),
        ];
        owned.extend(extra_entries);
        let entries: Vec<(String, &[u8])> = owned
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let bytes = write_zip_deterministic(&entries).expect("build test zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("parse test docx")
            .0
    }

    fn collect_paragraphs<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
        if elem.kind == NodeKind::Paragraph {
            out.push(elem);
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_paragraphs(ce, out);
            }
        }
    }

    fn part_paragraph_texts(pkg: &OoxmlPackage, part_path: &str) -> Vec<String> {
        let part_id = PartId::new(part_path).expect("valid part id");
        let part = pkg.part(&part_id).expect("part present");
        let mut paras = Vec::new();
        collect_paragraphs(&part.root, &mut paras);
        paras
            .into_iter()
            .map(project_final_paragraph_text)
            .collect()
    }

    fn canonical_prop_tokens(container: Option<&OoxmlElement>) -> Vec<String> {
        let Some(cont) = container else {
            return Vec::new();
        };
        let mut tokens = Vec::new();
        for child in &cont.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.namespace == XmlNamespace::Wml
                && matches!(
                    ce.local_name.as_ref(),
                    "sectPr" | "pPrChange" | "rPrChange" | "rsid" | "rsids" | "ins" | "del"
                )
            {
                continue;
            }
            let mut attrs: Vec<String> = ce
                .attributes
                .iter()
                .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.starts_with("rsid")))
                .map(|a| format!("{}={}", a.local_name, a.value))
                .collect();
            attrs.sort();
            let sub = canonical_prop_tokens(Some(ce));
            tokens.push(format!(
                "{}({}):[{}]",
                ce.local_name,
                attrs.join(","),
                sub.join(",")
            ));
        }
        tokens.sort();
        tokens
    }

    type ParaFmtSig = (String, Vec<String>, Vec<(String, Vec<String>)>);

    fn paragraph_fmt_signature(para: &OoxmlElement) -> ParaFmtSig {
        let text = project_final_paragraph_text(para);
        let ppr = para
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ParagraphProperties)
            .map(Arc::as_ref);
        let p_tokens = canonical_prop_tokens(ppr);

        let mut char_runs: Vec<(String, Vec<String>)> = Vec::new();
        for child in &para.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::Run {
                let rpr = ce
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.kind == NodeKind::RunProperties)
                    .map(Arc::as_ref);
                let r_tokens = canonical_prop_tokens(rpr);
                let r_text = project_final_paragraph_text_from_run(ce);
                if !r_text.is_empty() {
                    if let Some((last_text, last_fmt)) = char_runs.last_mut()
                        && *last_fmt == r_tokens
                    {
                        last_text.push_str(&r_text);
                    } else {
                        char_runs.push((r_text, r_tokens));
                    }
                }
            }
        }
        (text, p_tokens, char_runs)
    }

    fn project_final_paragraph_text_from_run(run: &OoxmlElement) -> String {
        let mut out = String::new();
        for child in &run.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            match ce.kind {
                NodeKind::Text => {
                    for tc in &ce.children {
                        if let Some(t) = tc.as_text() {
                            out.push_str(&t.value);
                        }
                    }
                }
                NodeKind::Tab => out.push('\t'),
                NodeKind::HardBreak => out.push('\n'),
                NodeKind::Drawing | NodeKind::NoteReference => out.push('\u{FFFC}'),
                _ => {}
            }
        }
        out
    }

    fn part_fmt_signatures(pkg: &OoxmlPackage, part_path: &str) -> Vec<ParaFmtSig> {
        let part_id = PartId::new(part_path).expect("valid part id");
        let part = pkg.part(&part_id).expect("part present");
        let mut paras = Vec::new();
        collect_paragraphs(&part.root, &mut paras);
        paras.into_iter().map(paragraph_fmt_signature).collect()
    }

    fn has_nested_del_inside_ins(elem: &OoxmlElement, in_ins: bool) -> bool {
        let now_in_ins =
            in_ins || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "ins");
        if in_ins
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "del" | "delText")
        {
            return true;
        }
        elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => has_nested_del_inside_ins(ce, now_in_ins),
            OoxmlNode::Text(_) => false,
        })
    }

    fn count_element_named(elem: &OoxmlElement, local: &str) -> usize {
        let self_hit =
            usize::from(elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == local);
        self_hit
            + elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|ce| count_element_named(ce, local))
                .sum::<usize>()
    }

    #[test]
    fn compare_identical_packages_emits_zero_revisions_and_enables_track_revisions() {
        let body = r#"
            <w:p><w:r><w:t>First paragraph unchanged.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Bold centered paragraph.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Same Header</w:t></w:r></w:p></w:hdr>"#
        );
        let fns = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note one</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let original = build_test_pkg(&TestPkgParts {
            body_xml: body,
            settings_xml: "",
            header_xml: Some(&hdr),
            footnotes_xml: Some(&fns),
            ..Default::default()
        });
        let revised = original.clone();
        let orig_bytes_before = original.to_bytes().expect("orig bytes");
        let rev_bytes_before = revised.to_bytes().expect("rev bytes");

        let opts = CompareOptions::default();
        let outcome =
            compare_packages(&original, &revised, &opts).expect("identical compare succeeds");

        assert_eq!(outcome.stats, CompareStats::default());
        assert!(!read_tracking_settings(&original).track_revisions);
        assert!(!read_tracking_settings(&revised).track_revisions);
        assert_eq!(original.to_bytes().expect("orig after"), orig_bytes_before);
        assert_eq!(revised.to_bytes().expect("rev after"), rev_bytes_before);

        assert!(read_tracking_settings(&outcome.package).track_revisions);
        assert!(
            RevisionInventory::scan(&outcome.package)
                .expect("inv")
                .groups
                .is_empty()
        );
        validate_package_invariants(&outcome.package).expect("valid invariants");
        assert_eq!(
            part_paragraph_texts(&outcome.package, "word/document.xml"),
            part_paragraph_texts(&original, "word/document.xml")
        );
    }

    #[test]
    fn compare_d9_accept_all_matches_revised_and_reject_all_matches_original() {
        let orig_body = r#"
            <w:p><w:r><w:t>Unchanged intro.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t xml:space="preserve">Hello 😀 world</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">end </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>italic</w:t></w:r></w:p>
            <w:p><w:ins w:id="99" w:author="Pre"><w:r><w:t>To be deleted whole.</w:t></w:r></w:ins></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>R1C1 old</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R2C1 delete</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R2C2 delete</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:p><w:r><w:t>With note</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
        "#;
        let rev_body = r#"
            <w:p><w:r><w:t>Unchanged intro.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Hello 😀🚀 updated world</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">end </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>italic</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>R1C1 new</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R3C1 insert</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R3C2 insert</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>R4C1 extra</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R4C2 extra</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:p><w:r><w:t>With note</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
            <w:p><w:ins w:id="77" w:author="PreRev"><w:r><w:t>Inserted block here.</w:t></w:r></w:ins></w:p>
        "#;
        let orig_hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Alpha</w:t></w:r></w:p></w:hdr>"#
        );
        let rev_hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Beta</w:t></w:r></w:p></w:hdr>"#
        );
        let orig_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote v1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let rev_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote v2</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );

        let original = build_test_pkg(&TestPkgParts {
            body_xml: orig_body,
            settings_xml: "",
            header_xml: Some(&orig_hdr),
            footnotes_xml: Some(&orig_fn),
            ..Default::default()
        });
        let revised = build_test_pkg(&TestPkgParts {
            body_xml: rev_body,
            settings_xml: "",
            header_xml: Some(&rev_hdr),
            footnotes_xml: Some(&rev_fn),
            ..Default::default()
        });

        let opts = CompareOptions {
            author: AuthorIdentity::new("Reviewer", Some("RV")).expect("valid author"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..CompareOptions::default()
        };
        let outcome = compare_packages(&original, &revised, &opts).expect("compare succeeds");

        assert!(read_tracking_settings(&outcome.package).track_revisions);
        assert_eq!(outcome.stats.fallback_whole_block_diffs, 0);
        assert!(outcome.stats.inserted_blocks > 0);
        assert!(outcome.stats.deleted_blocks > 0);
        assert!(outcome.stats.modified_paragraphs > 0);
        assert!(outcome.stats.modified_tables > 0);
        assert!(outcome.stats.formatting_changes > 0);

        for part in outcome.package.parts().values() {
            assert!(
                !has_nested_del_inside_ins(&part.root, false),
                "nested del inside ins in {}",
                part.part_id.as_str()
            );
        }

        let inv = RevisionInventory::scan(&outcome.package).expect("scan outcome");
        assert!(!inv.groups.is_empty());
        assert!(inv.reviewers.contains(&"Reviewer".to_owned()));

        validate_package_invariants(&outcome.package).expect("valid invariants");
        let saved = outcome.package.to_bytes().expect("serialize outcome");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen outcome");
        validate_package_invariants(&reopened).expect("valid reopened invariants");

        let mut orig_expected_store = TreePackageStore::new(original);
        accept_all_filtered(&mut orig_expected_store, &MarkupFilter::default()).expect("orig flat");
        let mut rev_expected_store = TreePackageStore::new(revised);
        accept_all_filtered(&mut rev_expected_store, &MarkupFilter::default()).expect("rev flat");

        let mut acc_store = TreePackageStore::new(reopened.clone());
        accept_all_filtered(&mut acc_store, &MarkupFilter::default()).expect("accept all");
        assert!(
            RevisionInventory::scan(acc_store.package())
                .expect("scan acc")
                .groups
                .is_empty()
        );

        let mut rej_store = TreePackageStore::new(reopened);
        reject_all_filtered(&mut rej_store, &MarkupFilter::default()).expect("reject all");
        assert!(
            RevisionInventory::scan(rej_store.package())
                .expect("scan rej")
                .groups
                .is_empty()
        );

        for story in [
            "word/document.xml",
            "word/header1.xml",
            "word/footnotes.xml",
        ] {
            assert_eq!(
                part_fmt_signatures(acc_store.package(), story),
                part_fmt_signatures(rev_expected_store.package(), story),
                "accept_all mismatch in {story}"
            );
            assert_eq!(
                part_fmt_signatures(rej_store.package(), story),
                part_fmt_signatures(orig_expected_store.package(), story),
                "reject_all mismatch in {story}"
            );
        }
    }

    #[test]
    fn compare_respects_options_flags_and_bounds_adversarial_inputs() {
        let orig_body = r#"
            <w:p><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>Same words with format.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell V1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
        let rev_body = r#"
            <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Same words with format.</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell V2</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
        "#;
        let orig_hdr =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr1</w:t></w:r></w:p></w:hdr>"#);
        let rev_hdr =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr2</w:t></w:r></w:p></w:hdr>"#);
        let orig_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let rev_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note2</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );

        let orig = build_test_pkg(&TestPkgParts {
            body_xml: orig_body,
            settings_xml: "",
            header_xml: Some(&orig_hdr),
            footnotes_xml: Some(&orig_fn),
            ..Default::default()
        });
        let rev = build_test_pkg(&TestPkgParts {
            body_xml: rev_body,
            settings_xml: "",
            header_xml: Some(&rev_hdr),
            footnotes_xml: Some(&rev_fn),
            ..Default::default()
        });

        let skip_opts = CompareOptions {
            compare_formatting: false,
            compare_tables: false,
            compare_headers_footers: false,
            compare_notes: false,
            ..CompareOptions::default()
        };
        let skipped = compare_packages(&orig, &rev, &skip_opts).expect("skip flags compare");
        assert_eq!(skipped.stats.formatting_changes, 0);
        assert_eq!(skipped.stats.modified_tables, 0);
        assert!(
            RevisionInventory::scan(&skipped.package)
                .expect("inv")
                .groups
                .is_empty()
        );
        assert_eq!(
            count_element_named(&skipped.package.main_part().root, "rPrChange"),
            0
        );
        assert_eq!(
            count_element_named(&skipped.package.main_part().root, "pPrChange"),
            0
        );
        assert_eq!(
            part_paragraph_texts(&skipped.package, "word/header1.xml"),
            vec!["Hdr1".to_owned()]
        );
        assert_eq!(
            part_paragraph_texts(&skipped.package, "word/footnotes.xml"),
            vec![String::new(), "Note1".to_owned()]
        );

        // Adversarial 1: paragraph exceeding MAX_COMPARE_TOKENS_PER_PARA
        let big_a: String = (0..=MAX_COMPARE_TOKENS_PER_PARA / 2 + 50)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let big_b: String = (0..=MAX_COMPARE_TOKENS_PER_PARA / 2 + 50)
            .map(|i| format!("z{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let adv_orig = build_test_pkg(&TestPkgParts {
            body_xml: &format!("<w:p><w:r><w:t>{big_a}</w:t></w:r></w:p>"),
            settings_xml: "",
            ..Default::default()
        });
        let adv_rev = build_test_pkg(&TestPkgParts {
            body_xml: &format!("<w:p><w:r><w:t>{big_b}</w:t></w:r></w:p>"),
            settings_xml: "",
            ..Default::default()
        });
        let adv_out = compare_packages(&adv_orig, &adv_rev, &CompareOptions::default())
            .expect("adversarial token cap falls back cleanly");
        assert!(adv_out.stats.fallback_whole_block_diffs > 0);
        validate_package_invariants(&adv_out.package).expect("valid invariants after fallback");

        let mut acc_adv = TreePackageStore::new(adv_out.package.clone());
        accept_all_filtered(&mut acc_adv, &MarkupFilter::default()).expect("accept fallback");
        assert_eq!(
            part_paragraph_texts(acc_adv.package(), "word/document.xml"),
            vec![big_b]
        );
        let mut rej_adv = TreePackageStore::new(adv_out.package);
        reject_all_filtered(&mut rej_adv, &MarkupFilter::default()).expect("reject fallback");
        assert_eq!(
            part_paragraph_texts(rej_adv.package(), "word/document.xml"),
            vec![big_a]
        );

        // Adversarial 2: under token cap, but edit distance exceeds MAX_DIFF_EDIT_STEPS
        let steps_a: String = (0..800)
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let steps_b: String = (0..800)
            .map(|i| format!("b{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let steps_orig = build_test_pkg(&TestPkgParts {
            body_xml: &format!("<w:p><w:r><w:t>{steps_a}</w:t></w:r></w:p>"),
            settings_xml: "",
            ..Default::default()
        });
        let steps_rev = build_test_pkg(&TestPkgParts {
            body_xml: &format!("<w:p><w:r><w:t>{steps_b}</w:t></w:r></w:p>"),
            settings_xml: "",
            ..Default::default()
        });
        let steps_out = compare_packages(&steps_orig, &steps_rev, &CompareOptions::default())
            .expect("edit budget fallback completes");
        assert!(steps_out.stats.fallback_whole_block_diffs > 0);
    }

    #[test]
    fn compare_handles_hyperlinks_styles_numbering_and_layout() {
        use rocx_contracts::MarkupViewMode;
        use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
        use rocx_layout::{LayoutOptions, layout_document_full};
        use rocx_store::{
            CONTENT_TYPE_NUMBERING, REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, Relationship,
            TargetMode, add_relationship, build_ooxml_part, ensure_part, read_xml_bounded,
        };

        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Base</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Base</w:t></w:r></w:p>"#,
            settings_xml: "",
            styles_extra: r#"<w:style w:type="paragraph" w:styleId="CustomHeading"><w:name w:val="CustomHeading"/><w:rPr><w:b/></w:rPr></w:style>"#,
            ..Default::default()
        });

        let main_id = rev.main_part_id().clone();
        let link_rid = add_relationship(
            &mut rev,
            Some(&main_id),
            REL_TYPE_HYPERLINK,
            "https://example.org/docs",
            TargetMode::External,
        )
        .expect("add link rel");

        // Add numbering.xml to both with colliding abstractNumId="0" and new numId="2" in rev.
        for (pkg, num_id, abs_id, fmt_val) in [
            (&mut orig, "1", "0", "decimal"),
            (&mut rev, "2", "0", "bullet"),
        ] {
            let num_xml = format!(
                r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="{abs_id}"><w:lvl w:ilvl="0"><w:numFmt w:val="{fmt_val}"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num></w:numbering>"#
            );
            let raw = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw");
            let mut w = rocx_store::WarningCollector::new(16);
            let pid = PartId::new("word/numbering.xml").expect("pid");
            let part =
                build_ooxml_part(pid.clone(), CONTENT_TYPE_NUMBERING, &raw, &mut w).expect("num");
            ensure_part(pkg, part).expect("ensure num");
            let mid = pkg.main_part_id().clone();
            add_relationship(
                pkg,
                Some(&mid),
                REL_TYPE_NUMBERING,
                "numbering.xml",
                TargetMode::Internal,
            )
            .expect("add num rel");
        }

        let rev_body_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Base </w:t></w:r><w:hyperlink r:id="{link_rid}"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p><w:p><w:pPr><w:pStyle w:val="CustomHeading"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Styled item</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let raw_doc =
            read_xml_bounded(rev_body_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("doc");
        let mut dw = rocx_store::WarningCollector::new(16);
        let doc_part = build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw_doc, &mut dw)
            .expect("doc part");
        ensure_part(&mut rev, doc_part).expect("replace rev doc");

        let outcome = compare_packages(&orig, &rev, &CompareOptions::default())
            .expect("compare with hyperlink, style, numbering");
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let ext_links: Vec<&Relationship> = outcome
            .package
            .relationships()
            .for_owner(Some(outcome.package.main_part_id()))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
            .collect();
        assert_eq!(ext_links.len(), 1);
        assert_eq!(ext_links[0].raw_target, "https://example.org/docs");

        let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles id");
        assert!(
            count_element_named(
                &outcome.package.part(&styles_pid).expect("styles").root,
                "style"
            ) >= 2
        );
        let num_pid = PartId::new("word/numbering.xml").expect("num pid");
        assert_eq!(
            count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
            2
        );

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        for mode in [
            MarkupViewMode::AllMarkup,
            MarkupViewMode::NoMarkup,
            MarkupViewMode::Original,
        ] {
            let layout = layout_document_full(
                &outcome.package,
                &measurer,
                None,
                &LayoutOptions {
                    markup_mode: mode,
                    ..LayoutOptions::default()
                },
            )
            .expect("layout mode succeeds");
            assert!(!layout.pages.is_empty());
        }

        let mut acc = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        assert_eq!(
            part_paragraph_texts(acc.package(), "word/document.xml"),
            vec!["Base Link".to_owned(), "Styled item".to_owned()]
        );

        let mut rej = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        assert_eq!(
            part_paragraph_texts(rej.package(), "word/document.xml"),
            vec!["Base".to_owned()]
        );
    }

    fn grid_col_widths(tbl: &OoxmlElement) -> Vec<String> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("tblGrid"))
            .map(|grid| {
                grid.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("gridCol"))
                    .filter_map(|e| e.wml_attr("w").map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn first_table_in_part<'a>(pkg: &'a OoxmlPackage, path: &str) -> &'a OoxmlElement {
        let pid = PartId::new(path).expect("valid part id");
        let part = pkg.part(&pid).expect("part present");
        let body = part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .expect("body");
        body.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Table || e.is_wml("tbl"))
            .expect("table in body")
    }

    fn trailing_sect_pgsz_width(pkg: &OoxmlPackage) -> Option<String> {
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))?;
        let sect = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))?;
        sect.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))
            .and_then(|pg| pg.wml_attr("w").map(str::to_owned))
    }

    fn replace_main_body_xml(pkg: &mut OoxmlPackage, doc_xml: &str) {
        use rocx_store::{WarningCollector, build_ooxml_part, ensure_part, read_xml_bounded};
        let main_id = pkg.main_part_id().clone();
        let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut w = WarningCollector::new(16);
        let part =
            build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw, &mut w).expect("doc part");
        ensure_part(pkg, part).expect("ensure main part");
    }

    fn add_numbered_def(pkg: &mut OoxmlPackage, num_id: &str, abs_id: &str, fmt: &str) {
        use rocx_store::{
            CONTENT_TYPE_NUMBERING, REL_TYPE_NUMBERING, WarningCollector, add_relationship,
            build_ooxml_part, ensure_part, read_xml_bounded,
        };
        let num_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="{abs_id}"><w:lvl w:ilvl="0"><w:numFmt w:val="{fmt}"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num></w:numbering>"#
        );
        let raw = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("num xml");
        let mut w = WarningCollector::new(16);
        let pid = PartId::new("word/numbering.xml").expect("num pid");
        let part = build_ooxml_part(pid, CONTENT_TYPE_NUMBERING, &raw, &mut w).expect("num part");
        ensure_part(pkg, part).expect("ensure num");
        let mid = pkg.main_part_id().clone();
        add_relationship(
            pkg,
            Some(&mid),
            REL_TYPE_NUMBERING,
            "numbering.xml",
            rocx_store::TargetMode::Internal,
        )
        .expect("num rel");
    }

    #[test]
    fn compare_formatting_false_preserves_distinct_rpr_on_adjacent_inserted_runs() {
        let orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Start here.</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        let rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve">Start </w:t></w:r><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">bold </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">italic </w:t></w:r><w:r><w:t>here.</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });

        let opts = CompareOptions {
            compare_formatting: false,
            ..CompareOptions::default()
        };
        let outcome = compare_packages(&orig, &rev, &opts).expect("compare succeeds");
        assert_eq!(outcome.stats.formatting_changes, 0);
        assert_eq!(
            count_element_named(&outcome.package.main_part().root, "rPrChange"),
            0
        );
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let mut acc = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        let (_, _, runs) = &part_fmt_signatures(acc.package(), "word/document.xml")[0];
        let run_texts: Vec<(&str, bool, bool)> = runs
            .iter()
            .map(|(txt, toks)| {
                let is_bold = toks.iter().any(|s| s.starts_with("b("));
                let is_italic = toks.iter().any(|s| s.starts_with("i("));
                (txt.as_str(), is_bold, is_italic)
            })
            .collect();
        assert_eq!(
            run_texts,
            vec![
                ("Start plain ", false, false),
                ("bold ", true, false),
                ("italic ", false, true),
                ("here.", false, false),
            ]
        );

        let mut rej = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        assert_eq!(
            part_fmt_signatures(rej.package(), "word/document.xml"),
            part_fmt_signatures(&orig, "word/document.xml")
        );
    }

    #[test]
    fn compare_table_col_count_change_falls_back_and_width_change_emits_tbl_grid_change() {
        // Case 1: 2-col table changes row 2 & grid to 3 cols -> whole-table fallback preserves D9 grid parity.
        let orig_col = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            ..Default::default()
        });
        let rev_col = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/><w:gridCol w:w="1500"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>H3</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            ..Default::default()
        });
        let col_out = compare_packages(&orig_col, &rev_col, &CompareOptions::default())
            .expect("col-count change compare");
        validate_package_invariants(&col_out.package).expect("valid invariants");

        let mut acc_col = TreePackageStore::new(col_out.package.clone());
        accept_all_filtered(&mut acc_col, &MarkupFilter::default()).expect("accept col");
        assert_eq!(
            grid_col_widths(first_table_in_part(acc_col.package(), "word/document.xml")),
            vec!["1500", "1500", "1500"]
        );
        assert_eq!(
            part_fmt_signatures(acc_col.package(), "word/document.xml"),
            part_fmt_signatures(&rev_col, "word/document.xml")
        );

        let mut rej_col = TreePackageStore::new(col_out.package);
        reject_all_filtered(&mut rej_col, &MarkupFilter::default()).expect("reject col");
        assert_eq!(
            grid_col_widths(first_table_in_part(rej_col.package(), "word/document.xml")),
            vec!["2000", "2000"]
        );
        assert_eq!(
            part_fmt_signatures(rej_col.package(), "word/document.xml"),
            part_fmt_signatures(&orig_col, "word/document.xml")
        );

        // Case 2: same 2 columns, column widths change -> emits <w:tblGridChange> with D9 grid parity.
        let orig_w = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            ..Default::default()
        });
        let rev_w = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:tbl><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3500"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1 edited</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            ..Default::default()
        });
        let w_out = compare_packages(&orig_w, &rev_w, &CompareOptions::default())
            .expect("grid width compare");
        assert_eq!(
            count_element_named(&w_out.package.main_part().root, "tblGridChange"),
            1
        );
        assert!(w_out.stats.formatting_changes > 0);
        validate_package_invariants(&w_out.package).expect("valid width grid invariants");

        let mut acc_w = TreePackageStore::new(w_out.package.clone());
        accept_all_filtered(&mut acc_w, &MarkupFilter::default()).expect("accept width");
        assert_eq!(
            grid_col_widths(first_table_in_part(acc_w.package(), "word/document.xml")),
            vec!["1500", "3500"]
        );
        assert_eq!(
            part_fmt_signatures(acc_w.package(), "word/document.xml"),
            part_fmt_signatures(&rev_w, "word/document.xml")
        );

        let mut rej_w = TreePackageStore::new(w_out.package);
        reject_all_filtered(&mut rej_w, &MarkupFilter::default()).expect("reject width");
        assert_eq!(
            grid_col_widths(first_table_in_part(rej_w.package(), "word/document.xml")),
            vec!["2000", "3000"]
        );
        assert_eq!(
            part_fmt_signatures(rej_w.package(), "word/document.xml"),
            part_fmt_signatures(&orig_w, "word/document.xml")
        );
    }

    #[test]
    fn compare_section_breaks_and_body_sect_pr_remap_hf_rels_and_preserve_d9_parity() {
        use rocx_store::{
            REL_TYPE_HEADER, WarningCollector, add_relationship, build_ooxml_part, ensure_part,
            read_xml_bounded,
        };

        let orig_hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Orig Hdr</w:t></w:r></w:p></w:hdr>"#
        );
        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec two</w:t></w:r></w:p>
            "#,
            settings_xml: "",
            header_xml: Some(&orig_hdr),
            ..Default::default()
        });

        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        let rev_main = rev.main_part_id().clone();
        // Put two header parts in rev with freshly allocated rIds distinct from orig's rIdHdr1.
        for (path, text) in [
            ("word/header1.xml", "Rev Hdr Default"),
            ("word/header_first.xml", "Rev Hdr First"),
        ] {
            let hdr_xml = format!(
                r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:hdr>"#
            );
            let raw = read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("hdr");
            let mut w = WarningCollector::new(16);
            let pid = PartId::new(path).expect("pid");
            let part = build_ooxml_part(pid, CONTENT_TYPE_HEADER, &raw, &mut w).expect("hdr part");
            ensure_part(&mut rev, part).expect("ensure hdr");
        }
        let rev_h_default = add_relationship(
            &mut rev,
            Some(&rev_main),
            REL_TYPE_HEADER,
            "header1.xml",
            rocx_store::TargetMode::Internal,
        )
        .expect("rel def");
        let rev_h_first = add_relationship(
            &mut rev,
            Some(&rev_main),
            REL_TYPE_HEADER,
            "header_first.xml",
            rocx_store::TargetMode::Internal,
        )
        .expect("rel first");
        // Keep trailing body sectPr in orig anchored to word/header1.xml as well, but change pgSz and add header_first on P2.
        let orig_main = orig.main_part_id().clone();
        let orig_body_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p><w:p><w:r><w:t>Sec two</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let rev_body_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:pPr><w:sectPr><w:pgSz w:w="14400" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec one</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:headerReference w:type="first" r:id="{rev_h_first}"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Sec two</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="{rev_h_default}"/><w:pgSz w:w="15840" w:h="12240"/></w:sectPr></w:body></w:document>"#
        );
        assert_ne!(orig_main.as_str(), "");
        replace_main_body_xml(&mut orig, &orig_body_xml);
        replace_main_body_xml(&mut rev, &rev_body_xml);

        let outcome =
            compare_packages(&orig, &rev, &CompareOptions::default()).expect("section compare");
        assert_eq!(
            count_element_named(&outcome.package.main_part().root, "sectPrChange"),
            1
        );
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let saved = outcome.package.to_bytes().expect("save");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        validate_package_invariants(&reopened).expect("valid reopened");

        let mut acc = TreePackageStore::new(reopened.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept sect");
        assert_eq!(
            trailing_sect_pgsz_width(acc.package()).as_deref(),
            Some("15840")
        );
        assert_eq!(
            part_paragraph_texts(acc.package(), "word/header1.xml"),
            vec!["Rev Hdr Default".to_owned()]
        );
        assert_eq!(
            part_paragraph_texts(acc.package(), "word/header_first.xml"),
            vec!["Rev Hdr First".to_owned()]
        );
        let acc_p1_sect_w = acc.package().main_part().root.children[0]
            .as_element()
            .and_then(|b| b.children.first())
            .and_then(OoxmlNode::as_element)
            .and_then(|p| super::find_ppr(p))
            .and_then(|ppr| super::extract_ppr_sect_pr(Some(ppr)))
            .and_then(|sp| {
                sp.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("pgSz"))
                    .and_then(|pg| pg.wml_attr("w").map(str::to_owned))
            });
        assert_eq!(acc_p1_sect_w.as_deref(), Some("14400"));

        let mut rej = TreePackageStore::new(reopened);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject sect");
        assert_eq!(
            trailing_sect_pgsz_width(rej.package()).as_deref(),
            Some("12240")
        );
        assert_eq!(
            part_paragraph_texts(rej.package(), "word/header1.xml"),
            vec!["Orig Hdr".to_owned()]
        );
        let rej_p2 = rej.package().main_part().root.children[0]
            .as_element()
            .and_then(|b| b.children.get(1))
            .and_then(OoxmlNode::as_element)
            .expect("p2");
        assert!(
            super::find_ppr(rej_p2)
                .and_then(|ppr| super::extract_ppr_sect_pr(Some(ppr)))
                .is_none()
        );
    }

    #[test]
    fn compare_syncs_refs_in_new_footnotes_and_inserted_table_rows() {
        use rocx_store::{
            REL_TYPE_HYPERLINK, WarningCollector, add_relationship, build_ooxml_part, ensure_part,
            read_xml_bounded,
        };

        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:p><w:r><w:t>Doc</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            ..Default::default()
        });
        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:p><w:r><w:t xml:space="preserve">Doc </w:t><w:footnoteReference w:id="2"/></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:p><w:pPr><w:pStyle w:val="RowCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr><w:rPr><w:rStyle w:val="RowRunStyle"/></w:rPr></w:pPr><w:r><w:t>Inserted row</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
            "#,
            settings_xml: "",
            footnotes_xml: Some(&format!(
                r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="2"><w:p><w:pPr><w:pStyle w:val="FnCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr></w:pPr><w:hyperlink r:id="rIdFnLink"><w:r><w:t>Fn Link</w:t></w:r></w:hyperlink></w:p></w:footnote></w:footnotes>"#
            )),
            styles_extra: r#"
                <w:style w:type="paragraph" w:styleId="FnCustomStyle"><w:name w:val="FnCustomStyle"/><w:rPr><w:i/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="RowCustomStyle"><w:name w:val="RowCustomStyle"/><w:rPr><w:b/></w:rPr></w:style>
                <w:style w:type="character" w:styleId="RowRunStyle"><w:name w:val="RowRunStyle"/><w:rPr><w:b/></w:rPr></w:style>
            "#,
            ..Default::default()
        });
        add_numbered_def(&mut orig, "1", "0", "decimal");
        add_numbered_def(&mut rev, "4", "0", "bullet");

        let fn_pid = PartId::new("word/footnotes.xml").expect("fn pid");
        let rev_fn_rel = add_relationship(
            &mut rev,
            Some(&fn_pid),
            REL_TYPE_HYPERLINK,
            "https://example.org/footnote",
            rocx_store::TargetMode::External,
        )
        .expect("fn link");
        let rev_fn_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="2"><w:p><w:pPr><w:pStyle w:val="FnCustomStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr></w:pPr><w:hyperlink r:id="{rev_fn_rel}"><w:r><w:t>Fn Link</w:t></w:r></w:hyperlink></w:p></w:footnote></w:footnotes>"#
        );
        let raw_fn =
            read_xml_bounded(rev_fn_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("raw fn");
        let mut w = WarningCollector::new(16);
        let fn_part =
            build_ooxml_part(fn_pid.clone(), CONTENT_TYPE_FOOTNOTES, &raw_fn, &mut w).expect("fn");
        ensure_part(&mut rev, fn_part).expect("ensure fn");

        let outcome =
            compare_packages(&orig, &rev, &CompareOptions::default()).expect("note & row sync");
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let fn_rels: Vec<_> = outcome
            .package
            .relationships()
            .for_owner(Some(&fn_pid))
            .iter()
            .filter(|r| r.rel_type == REL_TYPE_HYPERLINK)
            .collect();
        assert_eq!(fn_rels.len(), 1);
        assert_eq!(fn_rels[0].raw_target, "https://example.org/footnote");

        let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles");
        let styles_root = &outcome.package.part(&styles_pid).expect("styles part").root;
        for sid in ["FnCustomStyle", "RowCustomStyle", "RowRunStyle"] {
            assert!(
                styles_root.children.iter().any(|c| {
                    c.as_element()
                        .is_some_and(|e| e.wml_attr("styleId") == Some(sid))
                }),
                "missing synced style `{sid}`"
            );
        }

        let num_pid = PartId::new("word/numbering.xml").expect("num pid");
        assert_eq!(
            count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
            2
        );
    }

    #[test]
    fn compare_deduplicates_repeated_colliding_media_targets() {
        use rocx_store::{REL_TYPE_IMAGE, add_relationship, ensure_raw_part};

        let media_pid = PartId::new("word/media/image1.png").expect("media pid");
        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Start</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        ensure_raw_part(
            &mut orig,
            media_pid.clone(),
            "image/png",
            b"ORIG_PNG_BYTES".to_vec(),
        )
        .expect("orig media");
        let orig_main = orig.main_part_id().clone();
        let orig_img_rid = add_relationship(
            &mut orig,
            Some(&orig_main),
            REL_TYPE_IMAGE,
            "media/image1.png",
            rocx_store::TargetMode::Internal,
        )
        .expect("orig img rel");
        let orig_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:drawing r:embed="{orig_img_rid}"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        replace_main_body_xml(&mut orig, &orig_doc);

        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Start</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        ensure_raw_part(
            &mut rev,
            media_pid.clone(),
            "image/png",
            b"REV_PNG_BYTES_V2".to_vec(),
        )
        .expect("rev media");
        let rev_main = rev.main_part_id().clone();
        let rev_img_rid = add_relationship(
            &mut rev,
            Some(&rev_main),
            REL_TYPE_IMAGE,
            "media/image1.png",
            rocx_store::TargetMode::Internal,
        )
        .expect("rev img rel");
        let rev_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:drawing r:embed="{rev_img_rid}"/></w:r></w:p><w:p><w:r><w:drawing r:embed="{rev_img_rid}"/></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        replace_main_body_xml(&mut rev, &rev_doc);

        let outcome =
            compare_packages(&orig, &rev, &CompareOptions::default()).expect("media dedup");
        validate_package_invariants(&outcome.package).expect("valid invariants");
        assert_eq!(
            outcome.package.raw_part(&media_pid),
            Some(b"ORIG_PNG_BYTES".as_slice())
        );
        let cmp_media_keys: Vec<_> = outcome
            .package
            .raw_parts()
            .keys()
            .filter(|id| id.as_str().contains("cmp_"))
            .collect();
        assert_eq!(cmp_media_keys.len(), 1);
        assert_eq!(
            outcome.package.raw_part(cmp_media_keys[0]),
            Some(b"REV_PNG_BYTES_V2".as_slice())
        );
    }

    #[test]
    fn compare_flattens_unresolvable_residual_revisions_without_nesting() {
        let orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Baseline</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        let rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:p><w:ins><w:r><w:t>Unwrap me</w:t></w:r><w:del><w:r><w:delText>Nested</w:delText></w:r></w:del></w:ins><w:del><w:r><w:delText>Drop me</w:delText></w:r></w:del></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Kept row</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:trPr><w:del/></w:trPr><w:tc><w:p><w:r><w:delText>Deleted row</w:delText></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
            "#,
            settings_xml: "",
            ..Default::default()
        });

        let outcome = compare_packages(&orig, &rev, &CompareOptions::default())
            .expect("residual revision flatten");
        validate_package_invariants(&outcome.package).expect("valid invariants");
        for part in outcome.package.parts().values() {
            assert!(!has_nested_del_inside_ins(&part.root, false));
        }

        let mut acc = TreePackageStore::new(outcome.package);
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept flattened");
        assert_eq!(
            count_element_named(
                first_table_in_part(acc.package(), "word/document.xml"),
                "tr"
            ),
            1
        );
        assert_eq!(
            part_paragraph_texts(acc.package(), "word/document.xml"),
            vec![
                "Unwrap me".to_owned(),
                "Kept row".to_owned(),
                "After".to_owned()
            ]
        );
    }

    fn collect_resolved_rel_targets(
        pkg: &OoxmlPackage,
        elem: &OoxmlElement,
        local: &str,
        ns: &XmlNamespace,
        attr_local: &str,
        out: &mut Vec<String>,
    ) {
        if elem.namespace == *ns
            && elem.local_name.as_ref() == local
            && let Some(rid) = elem.attr(&XmlNamespace::Rels, attr_local)
            && let Some(rel) = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rid)
        {
            out.push(rel.raw_target.clone());
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_resolved_rel_targets(pkg, ce, local, ns, attr_local, out);
            }
        }
    }

    fn collect_drawing_raw_bytes(pkg: &OoxmlPackage, elem: &OoxmlElement, out: &mut Vec<Vec<u8>>) {
        if let Some(rid) = elem.attr(&XmlNamespace::Rels, "embed")
            && let Some(rel) = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rid)
            && let Some(target) = &rel.resolved_target
            && let Some(bytes) = pkg.raw_part(target)
        {
            out.push(bytes.to_vec());
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                collect_drawing_raw_bytes(pkg, ce, out);
            }
        }
    }

    #[test]
    fn compare_detects_hyperlink_url_change_under_same_rid_and_ignores_renumbered_rid() {
        use rocx_store::REL_TYPE_HYPERLINK;

        let orig_changed_rid = "rId4";
        let orig_same_rid = "rId40";
        let rev_changed_rid = "rId4";
        let rev_same_rid = "rId90";

        let orig_rels = format!(
            r#"<Relationship Id="{orig_changed_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://old.example.org" TargetMode="External"/><Relationship Id="{orig_same_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://same.example.org" TargetMode="External"/>"#
        );
        let rev_rels = format!(
            r#"<Relationship Id="{rev_changed_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://new.example.org" TargetMode="External"/><Relationship Id="{rev_same_rid}" Type="{REL_TYPE_HYPERLINK}" Target="https://same.example.org" TargetMode="External"/>"#
        );
        let orig_body = format!(
            r#"<w:p><w:hyperlink r:id="{orig_changed_rid}"><w:r><w:t>Docs</w:t></w:r></w:hyperlink></w:p>
               <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:hyperlink r:id="{orig_changed_rid}"><w:r><w:t>RowLink</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>
               <w:p><w:hyperlink r:id="{orig_same_rid}"><w:r><w:t>Stable</w:t></w:r></w:hyperlink></w:p>
               <w:p><w:r><w:t xml:space="preserve">Edit </w:t></w:r><w:hyperlink r:id="{orig_same_rid}"><w:r><w:t>KeepLink</w:t></w:r></w:hyperlink></w:p>"#
        );
        let rev_body = format!(
            r#"<w:p><w:hyperlink r:id="{rev_changed_rid}"><w:r><w:t>Docs</w:t></w:r></w:hyperlink></w:p>
               <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:hyperlink r:id="{rev_changed_rid}"><w:r><w:t>RowLink</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>
               <w:p><w:hyperlink r:id="{rev_same_rid}"><w:r><w:t>Stable</w:t></w:r></w:hyperlink></w:p>
               <w:p><w:r><w:t xml:space="preserve">Updated </w:t></w:r><w:hyperlink r:id="{rev_same_rid}"><w:r><w:t>KeepLink</w:t></w:r></w:hyperlink></w:p>"#
        );

        let orig = build_test_pkg(&TestPkgParts {
            body_xml: &orig_body,
            settings_xml: "",
            doc_rels_extra: &orig_rels,
            ..Default::default()
        });
        let rev = build_test_pkg(&TestPkgParts {
            body_xml: &rev_body,
            settings_xml: "",
            doc_rels_extra: &rev_rels,
            ..Default::default()
        });

        let outcome =
            compare_packages(&orig, &rev, &CompareOptions::default()).expect("hyperlink compare");
        validate_package_invariants(&outcome.package).expect("valid invariants");

        // Paragraph 1 & table row 1 must track changes; Paragraph 2 ("Stable") has 0 changes;
        // Paragraph 3 only diffs "Edit" -> "Updated" (not the renumbered KeepLink).
        let body = outcome.package.main_part().root.children[0]
            .as_element()
            .expect("body");
        assert_eq!(
            count_element_named(body.children[2].as_element().unwrap(), "ins"),
            0
        );
        assert_eq!(
            count_element_named(body.children[2].as_element().unwrap(), "del"),
            0
        );
        let p3_del_texts = project_final_paragraph_text(body.children[3].as_element().unwrap());
        assert_eq!(p3_del_texts, "Updated KeepLink");
        assert_eq!(
            count_element_named(body.children[3].as_element().unwrap(), "hyperlink"),
            1
        );

        let inv = RevisionInventory::scan(&outcome.package).expect("scan");
        assert!(!inv.groups.is_empty());

        let mut acc = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        let mut acc_urls = Vec::new();
        collect_resolved_rel_targets(
            acc.package(),
            &acc.package().main_part().root,
            "hyperlink",
            &XmlNamespace::Wml,
            "id",
            &mut acc_urls,
        );
        assert_eq!(
            acc_urls,
            vec![
                "https://new.example.org".to_owned(),
                "https://new.example.org".to_owned(),
                "https://same.example.org".to_owned(),
                "https://same.example.org".to_owned(),
            ]
        );

        let mut rej = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        let mut rej_urls = Vec::new();
        collect_resolved_rel_targets(
            rej.package(),
            &rej.package().main_part().root,
            "hyperlink",
            &XmlNamespace::Wml,
            "id",
            &mut rej_urls,
        );
        assert_eq!(
            rej_urls,
            vec![
                "https://old.example.org".to_owned(),
                "https://old.example.org".to_owned(),
                "https://same.example.org".to_owned(),
                "https://same.example.org".to_owned(),
            ]
        );
    }

    #[test]
    fn compare_detects_drawing_image_bytes_change_under_same_rid_and_ignores_renumbered_rid() {
        use rocx_store::{DRAWINGML_NS, PIC_NS, REL_TYPE_IMAGE, WP_NS};

        let orig_rels = format!(
            r#"<Relationship Id="rId4" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId40" Type="{REL_TYPE_IMAGE}" Target="media/shared_a.png"/>"#
        );
        let rev_rels = format!(
            r#"<Relationship Id="rId4" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/><Relationship Id="rId90" Type="{REL_TYPE_IMAGE}" Target="media/shared_b.png"/>"#
        );

        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
            settings_xml: "",
            doc_rels_extra: &orig_rels,
            extra_raw_parts: &[
                ("word/media/image1.png", "image/png", b"ORIG_PNG_BYTES"),
                ("word/media/shared_a.png", "image/png", b"SHARED_PNG_BYTES"),
            ],
            ..Default::default()
        });
        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:r><w:t>Placeholder</w:t></w:r></w:p>"#,
            settings_xml: "",
            doc_rels_extra: &rev_rels,
            extra_raw_parts: &[
                ("word/media/image1.png", "image/png", b"REV_PNG_BYTES_V2"),
                ("word/media/shared_b.png", "image/png", b"SHARED_PNG_BYTES"),
            ],
            ..Default::default()
        });

        let drawing_xml = |rid: &str| {
            format!(
                r#"<w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
            )
        };
        let orig_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Caption old </w:t></w:r><w:r>{}</w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#,
            drawing_xml("rId4"),
            drawing_xml("rId40"),
            drawing_xml("rId40"),
        );
        let rev_doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:r><w:t xml:space="preserve">Caption new </w:t></w:r><w:r>{}</w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body></w:document>"#,
            drawing_xml("rId4"),
            drawing_xml("rId90"),
            drawing_xml("rId90"),
        );
        replace_main_body_xml(&mut orig, &orig_doc);
        replace_main_body_xml(&mut rev, &rev_doc);

        let outcome =
            compare_packages(&orig, &rev, &CompareOptions::default()).expect("drawing compare");
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let body = outcome.package.main_part().root.children[0]
            .as_element()
            .expect("body");
        // Paragraph 1 tracked change emitted; Paragraph 2 identical; Paragraph 3 has 1 drawing (Equal!).
        assert!(count_element_named(body.children[0].as_element().unwrap(), "ins") > 0);
        assert!(count_element_named(body.children[0].as_element().unwrap(), "del") > 0);
        assert_eq!(
            count_element_named(body.children[1].as_element().unwrap(), "ins"),
            0
        );
        assert_eq!(
            count_element_named(body.children[1].as_element().unwrap(), "del"),
            0
        );
        assert_eq!(
            count_element_named(body.children[2].as_element().unwrap(), "drawing"),
            1
        );

        let mut acc = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        let mut acc_bytes = Vec::new();
        collect_drawing_raw_bytes(
            acc.package(),
            &acc.package().main_part().root,
            &mut acc_bytes,
        );
        assert_eq!(
            acc_bytes,
            vec![
                b"REV_PNG_BYTES_V2".to_vec(),
                b"SHARED_PNG_BYTES".to_vec(),
                b"SHARED_PNG_BYTES".to_vec(),
            ]
        );

        let mut rej = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        let mut rej_bytes = Vec::new();
        collect_drawing_raw_bytes(
            rej.package(),
            &rej.package().main_part().root,
            &mut rej_bytes,
        );
        assert_eq!(
            rej_bytes,
            vec![
                b"ORIG_PNG_BYTES".to_vec(),
                b"SHARED_PNG_BYTES".to_vec(),
                b"SHARED_PNG_BYTES".to_vec(),
            ]
        );
    }

    fn resolve_para_list_num_fmt(pkg: &OoxmlPackage, para: &OoxmlElement) -> Option<String> {
        let num_id = super::find_ppr(para)?
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("numPr"))?
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("numId"))?
            .wml_attr("val")?;
        let num_pid = super::find_numbering_part_id(pkg)?;
        let num_part = pkg.part(&num_pid)?;
        let (nums, abstracts) = super::index_numbering_defs(num_part);
        let abs_id = nums
            .get(num_id)?
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("abstractNumId"))?
            .wml_attr("val")?;
        abstracts
            .get(abs_id)?
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("lvl"))?
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("numFmt"))?
            .wml_attr("val")
            .map(str::to_owned)
    }

    #[test]
    fn compare_remaps_colliding_num_id_and_preserves_d9_list_fidelity() {
        let mut orig = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        let mut rev = build_test_pkg(&TestPkgParts {
            body_xml: r#"
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="RevListStyle"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item two</w:t></w:r></w:p>
            "#,
            settings_xml: "",
            styles_extra: r#"<w:style w:type="paragraph" w:styleId="RevListStyle"><w:name w:val="RevListStyle"/><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
            ..Default::default()
        });
        add_numbered_def(&mut orig, "1", "0", "bullet");
        add_numbered_def(&mut rev, "1", "0", "decimal");

        let outcome = compare_packages(&orig, &rev, &CompareOptions::default())
            .expect("colliding numId compare");
        validate_package_invariants(&outcome.package).expect("valid invariants");

        let num_pid = PartId::new("word/numbering.xml").expect("num pid");
        assert_eq!(
            count_element_named(&outcome.package.part(&num_pid).expect("num").root, "num"),
            2
        );
        assert!(count_element_named(&outcome.package.main_part().root, "pPrChange") >= 1);

        // Imported style must also point to the remapped decimal numId ("2"), not colliding "1".
        let styles_pid = rocx_store::styles_part_id(&outcome.package).expect("styles");
        let rev_style = outcome
            .package
            .part(&styles_pid)
            .expect("styles part")
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("style") && c.wml_attr("styleId") == Some("RevListStyle"))
            .expect("rev style");
        let style_num_id = rev_style
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("numPr"))
            })
            .and_then(|np| {
                np.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("numId"))
            })
            .and_then(|nid| nid.wml_attr("val"));
        assert_eq!(style_num_id, Some("2"));

        let mut acc = TreePackageStore::new(outcome.package.clone());
        accept_all_filtered(&mut acc, &MarkupFilter::default()).expect("accept all");
        let mut acc_paras = Vec::new();
        collect_paragraphs(&acc.package().main_part().root, &mut acc_paras);
        assert_eq!(acc_paras.len(), 2);
        assert_eq!(
            resolve_para_list_num_fmt(acc.package(), acc_paras[0]).as_deref(),
            Some("decimal")
        );
        assert_eq!(
            resolve_para_list_num_fmt(acc.package(), acc_paras[1]).as_deref(),
            Some("decimal")
        );

        let mut rej = TreePackageStore::new(outcome.package);
        reject_all_filtered(&mut rej, &MarkupFilter::default()).expect("reject all");
        let mut rej_paras = Vec::new();
        collect_paragraphs(&rej.package().main_part().root, &mut rej_paras);
        assert_eq!(rej_paras.len(), 1);
        assert_eq!(
            resolve_para_list_num_fmt(rej.package(), rej_paras[0]).as_deref(),
            Some("bullet")
        );

        // Semantically equivalent numId="1" under different abstractNumId reuses original numId with zero diffs.
        let mut rev_equiv = build_test_pkg(&TestPkgParts {
            body_xml: r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item one</w:t></w:r></w:p>"#,
            settings_xml: "",
            ..Default::default()
        });
        add_numbered_def(&mut rev_equiv, "1", "7", "bullet");
        let equiv_out = compare_packages(&orig, &rev_equiv, &CompareOptions::default())
            .expect("equiv numId compare");
        assert_eq!(equiv_out.stats, CompareStats::default());
        assert_eq!(
            count_element_named(&equiv_out.package.part(&num_pid).expect("num").root, "num"),
            1
        );
    }
}
