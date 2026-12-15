use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{
    AuthorColorIndex, MarkupFilter, MarkupViewMode, NodeId, PartId, RevisionChangeId, RevisionKind,
};
use rocx_layout::MarkupCatalog;
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, XmlNamespace};
use serde::{Deserialize, Serialize};

use crate::error::ReviewError;
use crate::limits::{MAX_REVIEW_SCAN_NODES, MAX_REVISIONS_PER_DOCUMENT};

const MAX_SCAN_DEPTH: usize = 512;
const MAX_SUMMARY_BYTES: usize = 256;
const MAX_SUMMARY_DEPTH: usize = 32;
const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0100_0000_01b3;

/// Single revision element discovered during [`RevisionInventory::scan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeAtom {
    /// OOXML `w:id` attribute value.
    pub revision_id: Box<str>,
    /// Story part containing this revision node.
    pub part_id: PartId,
    /// Element [`NodeId`] of the revision marker or wrapper.
    pub node_id: NodeId,
    /// Enclosing `<w:p>` [`NodeId`], if this revision lies inside a paragraph.
    pub paragraph_id: Option<NodeId>,
    /// Semantic classification of this revision.
    pub kind: RevisionKind,
    /// Revision author (`w:author`), empty if omitted in XML.
    pub author: Box<str>,
    /// Optional ISO-8601 revision timestamp (`w:date`).
    pub date: Option<Box<str>>,
    /// Compact plain-text summary of the revised content or property change.
    pub summary_text: Box<str>,
    /// `true` when an enclosing or contained content control locks this revision.
    pub locked: bool,
}

impl ChangeAtom {
    /// Returns the OOXML `w:id` string.
    #[must_use]
    pub fn revision_id(&self) -> &str {
        &self.revision_id
    }

    /// Returns the revision author display name.
    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    /// Returns the optional revision timestamp.
    #[must_use]
    pub fn date(&self) -> Option<&str> {
        self.date.as_deref()
    }

    /// Returns the compact summary text for this revision atom.
    #[must_use]
    pub fn summary_text(&self) -> &str {
        &self.summary_text
    }
}

/// Atomic group of one or more [`ChangeAtom`]s that must resolve together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeGroup {
    /// Deterministic identifier assigned during [`RevisionInventory::scan`].
    pub group_id: RevisionChangeId,
    /// All OOXML `w:id` values (including move range markers) resolved atomically with this group.
    pub revision_ids: BTreeSet<String>,
    /// Story part of the primary atom.
    pub primary_part_id: PartId,
    /// Element [`NodeId`] of the primary atom.
    pub primary_node_id: NodeId,
    /// Semantic kind of the primary atom.
    pub primary_kind: RevisionKind,
    /// Primary author name (`w:author`).
    pub author: String,
    /// Primary ISO-8601 timestamp (`w:date`), if present.
    pub date: Option<String>,
    /// Member revision atoms in deterministic scan order.
    pub atoms: Vec<ChangeAtom>,
    /// `true` if any member atom is locked by a content control.
    pub locked: bool,
}

impl ChangeGroup {
    /// Returns the primary author name for this group.
    #[must_use]
    pub fn author(&self) -> &str {
        &self.author
    }

    /// Returns the primary ISO-8601 timestamp for this group, if present.
    #[must_use]
    pub fn date(&self) -> Option<&str> {
        self.date.as_deref()
    }

    /// Returns `true` when at least one atom in this group is visible under `filter`.
    #[must_use]
    pub fn is_visible(&self, filter: &MarkupFilter) -> bool {
        self.atoms.iter().any(|atom| is_atom_visible(atom, filter))
    }
}

/// Deterministic document-wide inventory of tracked revisions and reviewer metadata.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RevisionInventory {
    /// Atomic change groups in deterministic Body -> Headers -> Footers -> Notes reading order.
    pub groups: Vec<ChangeGroup>,
    /// Sorted unique reviewer display names across scanned revisions.
    pub reviewers: Vec<String>,
    /// Deterministic 0..8 markup palette assignments for document markup authors.
    pub author_colors: BTreeMap<String, AuthorColorIndex>,
}

impl RevisionInventory {
    /// Scans all story parts (`document`, `hdr`, `ftr`, `footnotes`, `endnotes`) in `pkg`
    /// and groups paired moves, deleted table rows, and shared revision IDs atomically.
    pub fn scan(pkg: &OoxmlPackage) -> Result<Self, ReviewError> {
        let mut ctx = ScanContext::default();
        for part in collect_story_parts(pkg) {
            let start_idx = ctx.atoms.len();
            let mut part_moves = PartMoveRanges::default();
            scan_element(
                &mut ctx,
                &mut part_moves,
                part,
                &part.root,
                ScopeFlags::default(),
                0,
            )?;
            prune_unpaired_custom_xml_atoms(&mut ctx.atoms, start_idx, &part_moves.paired_custom_xml);
        }
        ctx.authors = ctx
            .atoms
            .iter()
            .map(|item| item.atom.author())
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect();

        let groups = build_groups(ctx.atoms, &ctx.range_ids_by_move);
        let reviewers: Vec<String> = ctx.authors.iter().cloned().collect();
        let author_colors = resolve_author_colors(pkg, &ctx.authors);

        Ok(Self {
            groups,
            reviewers,
            author_colors,
        })
    }

    /// Looks up a group by `group_id`.
    #[must_use]
    pub fn group(&self, group_id: RevisionChangeId) -> Option<&ChangeGroup> {
        self.groups.iter().find(|g| g.group_id == group_id)
    }

    /// Returns the next visible change group after `current`, wrapping cleanly around `self.groups`.
    #[must_use]
    pub fn next_group(
        &self,
        current: Option<RevisionChangeId>,
        filter: &MarkupFilter,
    ) -> Option<&ChangeGroup> {
        let Some(curr_id) = current else {
            return self.groups.iter().find(|g| g.is_visible(filter));
        };
        let Some(pos) = self.groups.iter().position(|g| g.group_id == curr_id) else {
            return self.groups.iter().find(|g| g.is_visible(filter));
        };
        self.groups[pos + 1..]
            .iter()
            .chain(self.groups[..=pos].iter())
            .find(|g| g.is_visible(filter))
    }

    /// Returns the previous visible change group before `current`, wrapping cleanly around `self.groups`.
    #[must_use]
    pub fn prev_group(
        &self,
        current: Option<RevisionChangeId>,
        filter: &MarkupFilter,
    ) -> Option<&ChangeGroup> {
        let Some(curr_id) = current else {
            return self.groups.iter().rev().find(|g| g.is_visible(filter));
        };
        let Some(pos) = self.groups.iter().position(|g| g.group_id == curr_id) else {
            return self.groups.iter().rev().find(|g| g.is_visible(filter));
        };
        self.groups[..pos]
            .iter()
            .rev()
            .chain(self.groups[pos..].iter().rev())
            .find(|g| g.is_visible(filter))
    }
}

/// Stateful cursor navigating visible change groups within a [`RevisionInventory`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionNavigator {
    current: Option<RevisionChangeId>,
}

impl RevisionNavigator {
    /// Creates a new navigator positioned before the first change group.
    #[must_use]
    pub const fn new() -> Self {
        Self { current: None }
    }

    /// Creates a navigator anchored at `current`.
    #[must_use]
    pub const fn with_current(current: Option<RevisionChangeId>) -> Self {
        Self { current }
    }

    /// Returns the currently selected [`RevisionChangeId`], if any.
    #[must_use]
    pub const fn current(&self) -> Option<RevisionChangeId> {
        self.current
    }

    /// Updates the current selection explicitly.
    pub fn set_current(&mut self, current: Option<RevisionChangeId>) {
        self.current = current;
    }

    /// Advances to the next visible change group (wrapping cleanly) and updates `current`.
    pub fn next<'a>(
        &mut self,
        inventory: &'a RevisionInventory,
        filter: &MarkupFilter,
    ) -> Option<&'a ChangeGroup> {
        let next = inventory.next_group(self.current, filter);
        self.current = next.map(|g| g.group_id);
        next
    }

    /// Moves to the previous visible change group (wrapping cleanly) and updates `current`.
    pub fn prev<'a>(
        &mut self,
        inventory: &'a RevisionInventory,
        filter: &MarkupFilter,
    ) -> Option<&'a ChangeGroup> {
        let prev = inventory.prev_group(self.current, filter);
        self.current = prev.map(|g| g.group_id);
        prev
    }
}

pub(crate) fn is_atom_visible(atom: &ChangeAtom, filter: &MarkupFilter) -> bool {
    if !filter.is_author_visible(atom.author()) {
        return false;
    }
    match atom.kind {
        RevisionKind::FormatChange | RevisionKind::NumberingChange => filter.show_formatting,
        RevisionKind::Insertion
        | RevisionKind::Deletion
        | RevisionKind::MoveFrom
        | RevisionKind::MoveTo
        | RevisionKind::ParagraphMarkInsert
        | RevisionKind::ParagraphMarkDelete
        | RevisionKind::TableRowInsert
        | RevisionKind::TableRowDelete
        | RevisionKind::TableCellInsert
        | RevisionKind::TableCellDelete
        | RevisionKind::TableCellMerge
        | RevisionKind::CustomXmlInsert
        | RevisionKind::CustomXmlDelete
        | RevisionKind::CustomXmlMoveFrom
        | RevisionKind::CustomXmlMoveTo => filter.show_insertions_deletions,
    }
}

#[derive(Default)]
struct ScanContext {
    visited_nodes: usize,
    revision_count: usize,
    atoms: Vec<ScannedAtom>,
    range_ids_by_move: BTreeMap<String, BTreeSet<String>>,
    authors: BTreeSet<String>,
}

struct OpenMoveRange {
    range_id: String,
    move_name: String,
    author: Option<String>,
    date: Option<String>,
}

#[derive(Default)]
struct PartMoveRanges {
    open_from: Vec<OpenMoveRange>,
    open_to: Vec<OpenMoveRange>,
    open_custom_xml: Vec<(RevisionKind, String)>,
    paired_custom_xml: BTreeSet<(RevisionKind, String)>,
}

struct ScannedAtom {
    atom: ChangeAtom,
    move_name: Option<String>,
    deleted_row_key: Option<NodeId>,
}

#[derive(Clone, Copy, Default)]
struct ScopeFlags {
    paragraph_id: Option<NodeId>,
    in_locked_sdt: bool,
    in_ppr: bool,
    in_ppr_rpr: bool,
    in_trpr: bool,
    in_tcpr: bool,
    in_numpr: bool,
    in_pr_change: bool,
    deleted_row_id: Option<NodeId>,
}

fn collect_story_parts(pkg: &OoxmlPackage) -> Vec<&OoxmlPart> {
    let main_id = pkg.main_part_id();
    let main_part = pkg.main_part();
    let mut ordered = Vec::new();
    let mut headers = Vec::new();
    let mut footers = Vec::new();
    let mut footnotes = Vec::new();
    let mut endnotes = Vec::new();
    let mut comments = Vec::new();
    let mut extra_docs = Vec::new();

    if is_story_root_part(main_part) {
        ordered.push(main_part);
    }

    for part in pkg.parts().values() {
        if &part.part_id == main_id || !is_story_root_part(part) {
            continue;
        }
        match part.root.local_name.as_ref() {
            "hdr" => headers.push(part),
            "ftr" => footers.push(part),
            "footnotes" => footnotes.push(part),
            "endnotes" => endnotes.push(part),
            "comments" => comments.push(part),
            _ => extra_docs.push(part),
        }
    }

    ordered.extend(extra_docs);
    ordered.extend(headers);
    ordered.extend(footers);
    ordered.extend(footnotes);
    ordered.extend(endnotes);
    ordered.extend(comments);
    ordered
}

fn is_story_root_part(part: &OoxmlPart) -> bool {
    !part.part_id.as_str().ends_with(".rels")
        && part.root.namespace == XmlNamespace::Wml
        && matches!(
            part.root.local_name.as_ref(),
            "document" | "hdr" | "ftr" | "footnotes" | "endnotes" | "comments"
        )
}

pub(crate) fn resolve_author_colors(
    pkg: &OoxmlPackage,
    revision_authors: &BTreeSet<String>,
) -> BTreeMap<String, AuthorColorIndex> {
    let catalog = MarkupCatalog::from_package_for_mode(pkg, MarkupViewMode::AllMarkup);
    if revision_authors
        .iter()
        .all(|author| catalog.author_colors.contains_key(author))
    {
        return catalog.author_colors;
    }
    let mut combined: BTreeSet<String> = catalog.author_colors.into_keys().collect();
    combined.extend(revision_authors.iter().cloned());
    combined
        .into_iter()
        .enumerate()
        .map(|(idx, author)| (author, AuthorColorIndex::from_ordinal(idx)))
        .collect()
}

fn wml_or_unprefixed_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.wml_attr(local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

fn trimmed_non_empty_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    wml_or_unprefixed_attr(elem, local)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_property_change_local(local: &str) -> bool {
    matches!(
        local,
        "rPrChange"
            | "pPrChange"
            | "tblPrChange"
            | "tblPrExChange"
            | "trPrChange"
            | "tcPrChange"
            | "sectPrChange"
            | "tblGridChange"
    )
}

fn is_sdt_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::ContentControl
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "sdt")
}

fn sdt_lock_flags(sdt: &OoxmlElement) -> (bool, bool, bool) {
    let mut wrapper_locked = false;
    let mut content_locked = false;
    let mut data_bound = false;
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            e.kind == NodeKind::ContentControlProperties
                || (e.namespace == XmlNamespace::Wml && e.local_name.as_ref() == "sdtPr")
        })
    else {
        return (false, false, false);
    };
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControlDataBinding || ce.is_wml("dataBinding") {
            data_bound = true;
        }
        if ce.is_wml("lock")
            && let Some(val) = wml_or_unprefixed_attr(ce, "val")
        {
            match val {
                "sdtLocked" => wrapper_locked = true,
                "contentLocked" => content_locked = true,
                "sdtContentLocked" => {
                    wrapper_locked = true;
                    content_locked = true;
                }
                _ => {}
            }
        }
    }
    (wrapper_locked, content_locked, data_bound)
}

fn subtree_has_locked_sdt(
    elem: &OoxmlElement,
    visited_nodes: &mut usize,
) -> Result<bool, ReviewError> {
    let mut stack = vec![(0usize, elem)];
    while let Some((depth, cur)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            return Ok(false);
        }
        *visited_nodes += 1;
        if *visited_nodes > MAX_REVIEW_SCAN_NODES {
            return Err(ReviewError::ResourceLimitExceeded(format!(
                "review scan exceeded {MAX_REVIEW_SCAN_NODES} nodes"
            )));
        }
        if is_sdt_elem(cur) {
            let (wrapper_locked, content_locked, data_bound) = sdt_lock_flags(cur);
            if wrapper_locked || content_locked || data_bound {
                return Ok(true);
            }
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((depth + 1, ce.as_ref()));
            }
        }
    }
    Ok(false)
}

fn update_move_ranges(ctx: &mut ScanContext, part_moves: &mut PartMoveRanges, elem: &OoxmlElement) {
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    let local = elem.local_name.as_ref();
    let is_start = matches!(
        elem.kind,
        NodeKind::MoveFromRangeStart | NodeKind::MoveToRangeStart
    ) || matches!(local, "moveFromRangeStart" | "moveToRangeStart");
    if is_start {
        let is_from = elem.kind == NodeKind::MoveFromRangeStart || local == "moveFromRangeStart";
        let Some(move_name) = trimmed_non_empty_attr(elem, "name") else {
            return;
        };
        let range_id = trimmed_non_empty_attr(elem, "id").unwrap_or("");
        if !range_id.is_empty() {
            ctx.range_ids_by_move
                .entry(move_name.to_owned())
                .or_default()
                .insert(range_id.to_owned());
        }
        let target = if is_from {
            &mut part_moves.open_from
        } else {
            &mut part_moves.open_to
        };
        target.push(OpenMoveRange {
            range_id: range_id.to_owned(),
            move_name: move_name.to_owned(),
            author: wml_or_unprefixed_attr(elem, "author").map(str::to_owned),
            date: wml_or_unprefixed_attr(elem, "date").map(str::to_owned),
        });
        return;
    }
    let is_end = matches!(
        elem.kind,
        NodeKind::MoveFromRangeEnd | NodeKind::MoveToRangeEnd
    ) || matches!(local, "moveFromRangeEnd" | "moveToRangeEnd");
    if is_end && let Some(range_id) = trimmed_non_empty_attr(elem, "id") {
        let target = if elem.kind == NodeKind::MoveFromRangeEnd || local == "moveFromRangeEnd" {
            &mut part_moves.open_from
        } else {
            &mut part_moves.open_to
        };
        if let Some(pos) = target.iter().rposition(|r| r.range_id == range_id) {
            target.remove(pos);
        }
        return;
    }
    update_custom_xml_ranges(part_moves, elem);
}

fn is_custom_xml_kind(kind: RevisionKind) -> bool {
    matches!(
        kind,
        RevisionKind::CustomXmlInsert
            | RevisionKind::CustomXmlDelete
            | RevisionKind::CustomXmlMoveFrom
            | RevisionKind::CustomXmlMoveTo
    )
}

fn prune_unpaired_custom_xml_atoms(
    atoms: &mut Vec<ScannedAtom>,
    start_idx: usize,
    paired: &BTreeSet<(RevisionKind, String)>,
) {
    let mut idx = start_idx;
    let mut write_idx = start_idx;
    while idx < atoms.len() {
        let keep = !is_custom_xml_kind(atoms[idx].atom.kind)
            || paired.contains(&(atoms[idx].atom.kind, atoms[idx].atom.revision_id().to_owned()));
        if keep {
            if write_idx != idx {
                atoms.swap(write_idx, idx);
            }
            write_idx += 1;
        }
        idx += 1;
    }
    atoms.truncate(write_idx);
}

fn custom_xml_start_kind(local: &str) -> Option<RevisionKind> {
    match local {
        "customXmlInsRangeStart" => Some(RevisionKind::CustomXmlInsert),
        "customXmlDelRangeStart" => Some(RevisionKind::CustomXmlDelete),
        "customXmlMoveFromRangeStart" => Some(RevisionKind::CustomXmlMoveFrom),
        "customXmlMoveToRangeStart" => Some(RevisionKind::CustomXmlMoveTo),
        _ => None,
    }
}

fn custom_xml_end_kind(local: &str) -> Option<RevisionKind> {
    match local {
        "customXmlInsRangeEnd" => Some(RevisionKind::CustomXmlInsert),
        "customXmlDelRangeEnd" => Some(RevisionKind::CustomXmlDelete),
        "customXmlMoveFromRangeEnd" => Some(RevisionKind::CustomXmlMoveFrom),
        "customXmlMoveToRangeEnd" => Some(RevisionKind::CustomXmlMoveTo),
        _ => None,
    }
}

fn update_custom_xml_ranges(part_moves: &mut PartMoveRanges, elem: &OoxmlElement) {
    let local = elem.local_name.as_ref();
    let Some(range_id) = trimmed_non_empty_attr(elem, "id") else {
        return;
    };
    if let Some(kind) = custom_xml_start_kind(local) {
        part_moves.open_custom_xml.push((kind, range_id.to_owned()));
        return;
    }
    if let Some(kind) = custom_xml_end_kind(local)
        && let Some(pos) = part_moves
            .open_custom_xml
            .iter()
            .rposition(|(open_kind, open_id)| *open_kind == kind && open_id == range_id)
    {
        part_moves.open_custom_xml.remove(pos);
        part_moves.paired_custom_xml.insert((kind, range_id.to_owned()));
    }
}

fn classify_revision(elem: &OoxmlElement, scope: ScopeFlags) -> Option<RevisionKind> {
    if scope.in_pr_change || elem.namespace != XmlNamespace::Wml {
        return None;
    }
    let local = elem.local_name.as_ref();
    if is_property_change_local(local) {
        return Some(RevisionKind::FormatChange);
    }
    if scope.in_ppr_rpr {
        return match local {
            "ins" => Some(RevisionKind::ParagraphMarkInsert),
            "del" => Some(RevisionKind::ParagraphMarkDelete),
            "moveFrom" => Some(RevisionKind::MoveFrom),
            "moveTo" => Some(RevisionKind::MoveTo),
            _ => None,
        };
    }
    if scope.in_trpr {
        return match local {
            "ins" => Some(RevisionKind::TableRowInsert),
            "del" => Some(RevisionKind::TableRowDelete),
            _ => None,
        };
    }
    if scope.in_tcpr {
        return match local {
            "cellIns" => Some(RevisionKind::TableCellInsert),
            "cellDel" => Some(RevisionKind::TableCellDelete),
            "cellMerge" => Some(RevisionKind::TableCellMerge),
            _ => None,
        };
    }
    if scope.in_numpr {
        return match local {
            "numberingChange" => Some(RevisionKind::NumberingChange),
            "ins" => Some(RevisionKind::Insertion),
            _ => None,
        };
    }
    if let Some(kind) = custom_xml_start_kind(local) {
        return Some(kind);
    }
    match (elem.kind, local) {
        (NodeKind::RevisionInsert, _) | (_, "ins") => Some(RevisionKind::Insertion),
        (NodeKind::RevisionDelete, _) | (_, "del") => Some(RevisionKind::Deletion),
        (NodeKind::RevisionMoveFrom, _) | (_, "moveFrom") => Some(RevisionKind::MoveFrom),
        (NodeKind::RevisionMoveTo, _) | (_, "moveTo") => Some(RevisionKind::MoveTo),
        _ => None,
    }
}

fn push_truncated_text(out: &mut String, text: &str) {
    if out.len() >= MAX_SUMMARY_BYTES {
        return;
    }
    let remaining = MAX_SUMMARY_BYTES - out.len();
    if text.len() <= remaining {
        out.push_str(text);
        return;
    }
    let mut end = remaining;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&text[..end]);
}

fn extract_content_summary(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    let mut stack = vec![(0usize, elem)];
    while let Some((depth, cur)) = stack.pop() {
        if depth > MAX_SUMMARY_DEPTH || out.len() >= MAX_SUMMARY_BYTES {
            break;
        }
        if cur.kind == NodeKind::Text
            || cur.kind == NodeKind::DeletedText
            || (cur.namespace == XmlNamespace::Wml
                && matches!(cur.local_name.as_ref(), "t" | "delText" | "delInstrText"))
        {
            for child in &cur.children {
                if let Some(t) = child.as_text() {
                    push_truncated_text(&mut out, &t.value);
                }
            }
            continue;
        }
        if cur.kind == NodeKind::Tab || cur.is_wml("tab") {
            push_truncated_text(&mut out, "\t");
            continue;
        }
        if cur.kind == NodeKind::HardBreak || cur.is_wml("br") || cur.is_wml("cr") {
            push_truncated_text(&mut out, "\n");
            continue;
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((depth + 1, ce.as_ref()));
            }
        }
    }
    out
}

fn build_summary_text(elem: &OoxmlElement, kind: RevisionKind) -> Box<str> {
    match kind {
        RevisionKind::Insertion
        | RevisionKind::Deletion
        | RevisionKind::MoveFrom
        | RevisionKind::MoveTo => extract_content_summary(elem).into_boxed_str(),
        RevisionKind::FormatChange => format!("formatting ({})", elem.local_name).into_boxed_str(),
        RevisionKind::NumberingChange => "numbering change".into(),
        RevisionKind::ParagraphMarkInsert | RevisionKind::ParagraphMarkDelete => "\u{00B6}".into(),
        RevisionKind::TableRowInsert | RevisionKind::TableRowDelete => "table row".into(),
        RevisionKind::TableCellInsert => "table cell insert".into(),
        RevisionKind::TableCellDelete => "table cell delete".into(),
        RevisionKind::TableCellMerge => "cell merge".into(),
        RevisionKind::CustomXmlInsert => "custom XML insert".into(),
        RevisionKind::CustomXmlDelete => "custom XML delete".into(),
        RevisionKind::CustomXmlMoveFrom => "custom XML move from".into(),
        RevisionKind::CustomXmlMoveTo => "custom XML move to".into(),
    }
}

fn record_revision_atom(
    ctx: &mut ScanContext,
    part_moves: &PartMoveRanges,
    part_id: &PartId,
    elem: &OoxmlElement,
    kind: RevisionKind,
    scope: ScopeFlags,
) -> Result<(), ReviewError> {
    let Some(rev_id) = trimmed_non_empty_attr(elem, "id") else {
        return Ok(());
    };
    ctx.revision_count += 1;
    if ctx.revision_count > MAX_REVISIONS_PER_DOCUMENT {
        return Err(ReviewError::ResourceLimitExceeded(format!(
            "document exceeds {MAX_REVISIONS_PER_DOCUMENT} revisions"
        )));
    }

    let range_fallback = match kind {
        RevisionKind::MoveFrom => part_moves.open_from.last(),
        RevisionKind::MoveTo => part_moves.open_to.last(),
        _ => None,
    };
    let move_name = if matches!(kind, RevisionKind::MoveFrom | RevisionKind::MoveTo) {
        trimmed_non_empty_attr(elem, "name")
            .map(str::to_owned)
            .or_else(|| range_fallback.map(|r| r.move_name.clone()))
    } else {
        None
    };

    let author_str = wml_or_unprefixed_attr(elem, "author")
        .or_else(|| range_fallback.and_then(|r| r.author.as_deref()))
        .unwrap_or("");
    if !author_str.is_empty() {
        ctx.authors.insert(author_str.to_owned());
    }
    let date = wml_or_unprefixed_attr(elem, "date")
        .or_else(|| range_fallback.and_then(|r| r.date.as_deref()))
        .map(Box::<str>::from);

    let locked = scope.in_locked_sdt
        || (matches!(
            kind,
            RevisionKind::Insertion
                | RevisionKind::Deletion
                | RevisionKind::MoveFrom
                | RevisionKind::MoveTo
        ) && subtree_has_locked_sdt(elem, &mut ctx.visited_nodes)?);

    let deleted_row_key = if matches!(
        kind,
        RevisionKind::TableRowDelete
            | RevisionKind::TableCellDelete
            | RevisionKind::Deletion
            | RevisionKind::ParagraphMarkDelete
            | RevisionKind::MoveFrom
    ) {
        scope.deleted_row_id
    } else {
        None
    };

    ctx.atoms.push(ScannedAtom {
        atom: ChangeAtom {
            revision_id: rev_id.into(),
            part_id: part_id.clone(),
            node_id: elem.id,
            paragraph_id: scope.paragraph_id,
            kind,
            author: author_str.into(),
            date,
            summary_text: build_summary_text(elem, kind),
            locked,
        },
        move_name,
        deleted_row_key,
    });
    Ok(())
}

fn table_row_has_deleted_marker(tr: &OoxmlElement) -> bool {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .is_some_and(|trpr| {
            trpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("del") && trimmed_non_empty_attr(c, "id").is_some())
        })
}

fn table_cell_has_revision_marker(tc: &OoxmlElement) -> bool {
    tc.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .is_some_and(|tcpr| {
            tcpr.children.iter().filter_map(OoxmlNode::as_element).any(|c| {
                matches!(c.local_name.as_ref(), "cellIns" | "cellDel" | "cellMerge")
                    && trimmed_non_empty_attr(c, "id").is_some()
            })
        })
}

fn next_scope_for_element(
    elem: &OoxmlElement,
    scope: ScopeFlags,
    visited_nodes: &mut usize,
) -> Result<ScopeFlags, ReviewError> {
    let is_para = elem.kind == NodeKind::Paragraph || elem.is_wml("p");
    let is_ppr = elem.kind == NodeKind::ParagraphProperties || elem.is_wml("pPr");
    let is_rpr = elem.kind == NodeKind::RunProperties || elem.is_wml("rPr");
    let is_tr = elem.kind == NodeKind::TableRow || elem.is_wml("tr");
    let is_tc = elem.kind == NodeKind::TableCell || elem.is_wml("tc");
    let sdt_locked = if is_sdt_elem(elem) {
        let (_, content_locked, data_bound) = sdt_lock_flags(elem);
        content_locked || data_bound
    } else {
        false
    };
    let deleted_row_id = scope
        .deleted_row_id
        .or_else(|| (is_tr && table_row_has_deleted_marker(elem)).then_some(elem.id));
    let tr_locked =
        is_tr && deleted_row_id == Some(elem.id) && subtree_has_locked_sdt(elem, visited_nodes)?;
    let tc_locked = is_tc
        && table_cell_has_revision_marker(elem)
        && subtree_has_locked_sdt(elem, visited_nodes)?;

    Ok(ScopeFlags {
        paragraph_id: if is_para {
            Some(elem.id)
        } else {
            scope.paragraph_id
        },
        in_locked_sdt: scope.in_locked_sdt || sdt_locked || tr_locked || tc_locked,
        in_ppr: is_ppr,
        in_ppr_rpr: scope.in_ppr && is_rpr,
        in_trpr: elem.is_wml("trPr"),
        in_tcpr: elem.is_wml("tcPr"),
        in_numpr: scope.in_ppr && elem.is_wml("numPr"),
        in_pr_change: scope.in_pr_change
            || (elem.namespace == XmlNamespace::Wml && is_property_change_local(&elem.local_name)),
        deleted_row_id,
    })
}

fn scan_element(
    ctx: &mut ScanContext,
    part_moves: &mut PartMoveRanges,
    part: &OoxmlPart,
    elem: &OoxmlElement,
    scope: ScopeFlags,
    depth: usize,
) -> Result<(), ReviewError> {
    if depth > MAX_SCAN_DEPTH {
        return Ok(());
    }
    ctx.visited_nodes += 1;
    if ctx.visited_nodes > MAX_REVIEW_SCAN_NODES {
        return Err(ReviewError::ResourceLimitExceeded(format!(
            "review scan exceeded {MAX_REVIEW_SCAN_NODES} nodes"
        )));
    }

    if !scope.in_pr_change {
        update_move_ranges(ctx, part_moves, elem);
    }
    if let Some(kind) = classify_revision(elem, scope) {
        record_revision_atom(ctx, part_moves, &part.part_id, elem, kind, scope)?;
    }

    let child_scope = next_scope_for_element(elem, scope, &mut ctx.visited_nodes)?;
    let is_tr = elem.kind == NodeKind::TableRow || elem.is_wml("tr");
    if is_tr {
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && ce.is_wml("trPr")
            {
                scan_element(ctx, part_moves, part, ce, child_scope, depth + 1)?;
            }
        }
    }

    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_tr && ce.is_wml("trPr") {
            continue;
        }
        scan_element(ctx, part_moves, part, ce, child_scope, depth + 1)?;
    }
    Ok(())
}

fn uf_find(parent: &mut [usize], mut idx: usize) -> usize {
    while parent[idx] != idx {
        parent[idx] = parent[parent[idx]];
        idx = parent[idx];
    }
    idx
}

fn uf_union(parent: &mut [usize], a: usize, b: usize) {
    let ra = uf_find(parent, a);
    let rb = uf_find(parent, b);
    if ra != rb {
        if ra < rb {
            parent[rb] = ra;
        } else {
            parent[ra] = rb;
        }
    }
}

fn fnv1a_bytes(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(FNV1A_PRIME);
    }
}

fn fnv1a_u64(hash: &mut u64, value: u64) {
    fnv1a_bytes(hash, &value.to_le_bytes());
}

fn derive_stable_group_id(
    primary_part_id: &PartId,
    primary_node_id: NodeId,
    revision_ids: &BTreeSet<String>,
    used_ids: &mut BTreeSet<u64>,
) -> RevisionChangeId {
    let mut hash = FNV1A_OFFSET_BASIS;
    let part_bytes = primary_part_id.as_str().as_bytes();
    fnv1a_u64(
        &mut hash,
        u64::try_from(part_bytes.len()).unwrap_or(u64::MAX),
    );
    fnv1a_bytes(&mut hash, part_bytes);
    fnv1a_u64(&mut hash, primary_node_id.0);
    fnv1a_u64(
        &mut hash,
        u64::try_from(revision_ids.len()).unwrap_or(u64::MAX),
    );
    for rev_id in revision_ids {
        let id_bytes = rev_id.as_bytes();
        fnv1a_u64(&mut hash, u64::try_from(id_bytes.len()).unwrap_or(u64::MAX));
        fnv1a_bytes(&mut hash, id_bytes);
    }
    if hash == 0 {
        hash = 1;
    }
    while !used_ids.insert(hash) {
        hash = hash.wrapping_add(1);
        if hash == 0 {
            hash = 1;
        }
    }
    RevisionChangeId(hash)
}

fn build_groups(
    scanned: Vec<ScannedAtom>,
    range_ids_by_move: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<ChangeGroup> {
    if scanned.is_empty() {
        return Vec::new();
    }
    let mut parent: Vec<usize> = (0..scanned.len()).collect();
    let mut by_rev_id: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_move_name: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_deleted_row: BTreeMap<NodeId, usize> = BTreeMap::new();

    for (idx, item) in scanned.iter().enumerate() {
        if let Some(&prev) = by_rev_id.get(item.atom.revision_id()) {
            uf_union(&mut parent, prev, idx);
        } else {
            by_rev_id.insert(item.atom.revision_id(), idx);
        }
        if let Some(move_name) = item.move_name.as_deref() {
            if let Some(&prev) = by_move_name.get(move_name) {
                uf_union(&mut parent, prev, idx);
            } else {
                by_move_name.insert(move_name, idx);
            }
        }
        if let Some(row_id) = item.deleted_row_key {
            if let Some(&prev) = by_deleted_row.get(&row_id) {
                uf_union(&mut parent, prev, idx);
            } else {
                by_deleted_row.insert(row_id, idx);
            }
        }
    }

    let mut root_to_slot: BTreeMap<usize, usize> = BTreeMap::new();
    let mut grouped_atoms: Vec<(Vec<ChangeAtom>, BTreeSet<String>)> = Vec::new();

    for (idx, item) in scanned.into_iter().enumerate() {
        let root = uf_find(&mut parent, idx);
        let slot = if let Some(&existing) = root_to_slot.get(&root) {
            existing
        } else {
            let next_slot = grouped_atoms.len();
            root_to_slot.insert(root, next_slot);
            grouped_atoms.push((Vec::new(), BTreeSet::new()));
            next_slot
        };
        let entry = &mut grouped_atoms[slot];
        entry.1.insert(item.atom.revision_id().to_owned());
        if let Some(move_name) = item.move_name.as_deref()
            && let Some(range_ids) = range_ids_by_move.get(move_name)
        {
            entry.1.extend(range_ids.iter().cloned());
        }
        entry.0.push(item.atom);
    }

    let mut used_ids = BTreeSet::new();
    grouped_atoms
        .into_iter()
        .map(|(atoms, revision_ids)| {
            let first = &atoms[0];
            let locked = atoms.iter().any(|a| a.locked);
            let group_id =
                derive_stable_group_id(&first.part_id, first.node_id, &revision_ids, &mut used_ids);
            ChangeGroup {
                group_id,
                revision_ids,
                primary_part_id: first.part_id.clone(),
                primary_node_id: first.node_id,
                primary_kind: first.kind,
                author: first.author().to_owned(),
                date: first.date().map(str::to_owned),
                atoms,
                locked,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::{MarkupFilter, PartId, ResourceLimits, RevisionKind};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER,
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES,
        REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::{RevisionInventory, RevisionNavigator};
    use crate::error::ReviewError;
    use crate::limits::{MAX_REVIEW_SCAN_NODES, MAX_REVISIONS_PER_DOCUMENT};

    fn package_from_doc_xml(body_xml: &str, limits: &ResourceLimits) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("build zip");
        OoxmlPackage::from_bytes(&bytes, limits)
            .expect("open pkg")
            .0
    }

    #[test]
    fn inventory_groups_paired_moves_and_deleted_table_rows_atomically() {
        let doc_body = r#"
            <w:p>
                <w:moveFromRangeStart w:id="1" w:name="move1" w:author="Alice" w:date="2026-11-22T10:00:00Z"/>
                <w:moveFrom w:id="2" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:delText>moved text</w:delText></w:r></w:moveFrom>
                <w:moveFromRangeEnd w:id="1"/>
            </w:p>
            <w:p>
                <w:ins w:id="10" w:author="Bob" w:date="2026-11-22T10:01:00Z"><w:r><w:t>extra</w:t></w:r></w:ins>
            </w:p>
            <w:p>
                <w:moveToRangeStart w:id="3" w:name="move1" w:author="Alice" w:date="2026-11-22T10:00:00Z"/>
                <w:moveTo w:id="4" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>moved text</w:t></w:r></w:moveTo>
                <w:moveToRangeEnd w:id="3"/>
            </w:p>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Keep</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr>
                    <w:trPr><w:del w:id="20" w:author="Alice" w:date="2026-11-22T10:02:00Z"/></w:trPr>
                    <w:tc><w:p><w:del w:id="21" w:author="Alice" w:date="2026-11-22T10:02:00Z"><w:r><w:delText>Deleted row</w:delText></w:r></w:del></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
        let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
        let inv = RevisionInventory::scan(&pkg).expect("scan inventory");

        assert_eq!(inv.groups.len(), 3);
        assert_eq!(inv.reviewers, vec!["Alice".to_owned(), "Bob".to_owned()]);
        assert_eq!(inv.author_colors.len(), 2);

        let move_group = &inv.groups[0];
        assert_eq!(move_group.atoms.len(), 2);
        assert_eq!(move_group.atoms[0].kind, RevisionKind::MoveFrom);
        assert_eq!(move_group.atoms[1].kind, RevisionKind::MoveTo);
        assert_eq!(
            move_group.revision_ids,
            BTreeSet::from([
                "1".to_owned(),
                "2".to_owned(),
                "3".to_owned(),
                "4".to_owned()
            ])
        );

        let ins_group = &inv.groups[1];
        assert_eq!(ins_group.atoms.len(), 1);
        assert_eq!(ins_group.primary_kind, RevisionKind::Insertion);
        assert_eq!(ins_group.author(), "Bob");

        let row_group = &inv.groups[2];
        assert_eq!(row_group.primary_kind, RevisionKind::TableRowDelete);
        assert_eq!(row_group.atoms.len(), 2);
        assert_eq!(
            row_group.revision_ids,
            BTreeSet::from(["20".to_owned(), "21".to_owned()])
        );

        let all_filter = MarkupFilter::default();
        let g1 = inv.next_group(None, &all_filter).unwrap();
        assert_eq!(g1.group_id, move_group.group_id);
        let g2 = inv.next_group(Some(g1.group_id), &all_filter).unwrap();
        assert_eq!(g2.group_id, ins_group.group_id);
        let g3 = inv.next_group(Some(g2.group_id), &all_filter).unwrap();
        assert_eq!(g3.group_id, row_group.group_id);
        let wrap_fwd = inv.next_group(Some(g3.group_id), &all_filter).unwrap();
        assert_eq!(wrap_fwd.group_id, move_group.group_id);
        let wrap_back = inv
            .prev_group(Some(move_group.group_id), &all_filter)
            .unwrap();
        assert_eq!(wrap_back.group_id, row_group.group_id);

        let hide_bob = MarkupFilter {
            hidden_authors: BTreeSet::from(["Bob".to_owned()]),
            ..MarkupFilter::default()
        };
        let mut nav = RevisionNavigator::new();
        assert_eq!(
            nav.next(&inv, &hide_bob).map(|g| g.group_id),
            Some(move_group.group_id)
        );
        assert_eq!(
            nav.next(&inv, &hide_bob).map(|g| g.group_id),
            Some(row_group.group_id)
        );
        assert_eq!(
            nav.prev(&inv, &hide_bob).map(|g| g.group_id),
            Some(move_group.group_id)
        );
    }

    #[test]
    fn inventory_pairs_direct_named_moves_and_ignores_snapshot_changes() {
        let doc_body = r#"
            <w:p>
                <w:pPr>
                    <w:jc w:val="center"/>
                    <w:pPrChange w:id="30" w:author="Alice">
                        <w:pPr><w:jc w:val="left"/><w:rPr><w:ins w:id="999" w:author="SnapshotGhost"/></w:rPr></w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="11" w:name="direct1" w:author="Alice"><w:r><w:delText>A</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="12" w:name="direct1" w:author="Alice"><w:r><w:t>A</w:t></w:r></w:moveTo>
            </w:p>
        "#;
        let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
        let inv = RevisionInventory::scan(&pkg).unwrap();
        assert_eq!(inv.groups.len(), 2);
        assert_eq!(inv.groups[0].primary_kind, RevisionKind::FormatChange);
        assert_eq!(inv.groups[1].atoms.len(), 2);
        assert_eq!(
            inv.groups[1].revision_ids,
            BTreeSet::from(["11".to_owned(), "12".to_owned()])
        );
        assert!(!inv.reviewers.contains(&"SnapshotGhost".to_owned()));

        let hide_fmt = MarkupFilter {
            show_formatting: false,
            ..MarkupFilter::default()
        };
        let next = inv.next_group(None, &hide_fmt).unwrap();
        assert_eq!(next.group_id, inv.groups[1].group_id);
    }

    #[test]
    fn inventory_ignores_move_range_markers_inside_pr_change_snapshots() {
        let doc_body = r#"
            <w:p>
                <w:pPr>
                    <w:jc w:val="center"/>
                    <w:pPrChange w:id="30" w:author="Alice">
                        <w:pPr>
                            <w:moveFromRangeStart w:id="900" w:name="m1" w:author="Ghost"/>
                            <w:moveFromRangeEnd w:id="900"/>
                            <w:moveToRangeStart w:id="901" w:name="m1" w:author="Ghost"/>
                            <w:moveToRangeEnd w:id="901"/>
                        </w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="11" w:name="m1" w:author="Alice"><w:r><w:delText>A</w:delText></w:r></w:moveFrom>
                <w:moveTo w:id="12" w:name="m1" w:author="Alice"><w:r><w:t>A</w:t></w:r></w:moveTo>
            </w:p>
            <w:p>
                <w:pPr>
                    <w:pPrChange w:id="31" w:author="Alice">
                        <w:pPr>
                            <w:moveFromRangeStart w:id="902" w:name="archived_open" w:author="Ghost"/>
                        </w:pPr>
                    </w:pPrChange>
                </w:pPr>
                <w:moveFrom w:id="13" w:author="Alice"><w:r><w:delText>Unpaired</w:delText></w:r></w:moveFrom>
            </w:p>
        "#;
        let pkg = package_from_doc_xml(doc_body, &ResourceLimits::DEFAULT);
        let inv = RevisionInventory::scan(&pkg).unwrap();

        assert_eq!(inv.groups.len(), 4);
        let move_group = &inv.groups[1];
        assert_eq!(
            move_group.revision_ids,
            BTreeSet::from(["11".to_owned(), "12".to_owned()])
        );
        assert!(!move_group.revision_ids.contains("900"));
        assert!(!move_group.revision_ids.contains("901"));

        let unpaired_move_group = &inv.groups[3];
        assert_eq!(
            unpaired_move_group.revision_ids,
            BTreeSet::from(["13".to_owned()])
        );
        assert!(!unpaired_move_group.revision_ids.contains("902"));
        assert!(!inv.reviewers.contains(&"Ghost".to_owned()));
    }

    #[test]
    fn inventory_scans_headers_footers_footnotes_and_endnotes_deterministically() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rId5" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId6" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Body</w:t></w:r></w:ins></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:ins w:id="2" w:author="Alice"><w:r><w:t>Hdr</w:t></w:r></w:ins></w:p></w:hdr>"#
        );
        let ftr = format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:del w:id="3" w:author="Bob"><w:r><w:delText>Ftr</w:delText></w:r></w:del></w:p></w:ftr>"#
        );
        let fn_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:ins w:id="4" w:author="Alice"><w:r><w:t>Fn</w:t></w:r></w:ins></w:p></w:footnote></w:footnotes>"#
        );
        let en_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:ins w:id="5" w:author="Bob"><w:r><w:t>En</w:t></w:r></w:ins></w:p></w:endnote></w:endnotes>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/footer1.xml".to_owned(), ftr.as_bytes()),
            ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), en_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let inv = RevisionInventory::scan(&pkg).unwrap();
        let parts: Vec<PartId> = inv
            .groups
            .iter()
            .map(|g| g.primary_part_id.clone())
            .collect();
        assert_eq!(
            parts,
            vec![
                PartId::new("word/document.xml").unwrap(),
                PartId::new("word/header1.xml").unwrap(),
                PartId::new("word/footer1.xml").unwrap(),
                PartId::new("word/footnotes.xml").unwrap(),
                PartId::new("word/endnotes.xml").unwrap(),
            ]
        );
    }

    #[test]
    fn inventory_enforces_max_scan_nodes_and_max_revisions_limits() {
        let mut limits = ResourceLimits::DEFAULT;
        limits.max_inflate_ratio = 10_000;

        let mut many_paras = String::with_capacity(MAX_REVIEW_SCAN_NODES * 7);
        for _ in 0..=MAX_REVIEW_SCAN_NODES {
            many_paras.push_str("<w:p/>");
        }
        let pkg_nodes = package_from_doc_xml(&many_paras, &limits);
        assert!(matches!(
            RevisionInventory::scan(&pkg_nodes),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));

        let mut many_revs = String::from("<w:p>");
        for idx in 1..=(MAX_REVISIONS_PER_DOCUMENT + 1) {
            many_revs.push_str(&format!(r#"<w:ins w:id="{idx}" w:author="A"/>"#));
        }
        many_revs.push_str("</w:p>");
        let pkg_revs = package_from_doc_xml(&many_revs, &limits);
        assert!(matches!(
            RevisionInventory::scan(&pkg_revs),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));

        // Deeply nested unlocked <w:ins> inside an unlocked <w:sdt> shares MAX_REVIEW_SCAN_NODES budget.
        let mut nested = String::from("<w:p>");
        for _ in 0..700 {
            nested.push_str("<w:r><w:t>x</w:t></w:r>");
        }
        nested.push_str("</w:p>");
        for idx in 1..=200 {
            nested = format!(r#"<w:ins w:id="{idx}" w:author="A">{nested}</w:ins>"#);
        }
        let sdt_doc = format!(r#"<w:sdt><w:sdtPr/><w:sdtContent>{nested}</w:sdtContent></w:sdt>"#);
        let pkg_nested_sdt = package_from_doc_xml(&sdt_doc, &limits);
        assert!(matches!(
            RevisionInventory::scan(&pkg_nested_sdt),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));
    }

    #[test]
    fn inventory_scans_cell_numbering_custom_xml_del_instr_and_comments_with_filters() {
        use rocx_store::{CONTENT_TYPE_COMMENTS, REL_TYPE_COMMENTS};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:pPr><w:numPr><w:numberingChange w:id="1" w:author="Alice" w:original="%1."/></w:numPr></w:pPr>
                <w:customXmlInsRangeStart w:id="2" w:author="Alice" w:displacedByCustomXml="next"/>
                <w:customXmlInsRangeStart w:id="99" w:author="Ghost"/>
                <w:customXmlDelRangeStart w:id="3" w:author="Bob"/>
                <w:customXmlMoveFromRangeStart w:id="4" w:author="Carol"/>
                <w:customXmlMoveToRangeStart w:id="5" w:author="Carol"/>
                <w:del w:id="6" w:author="Bob"><w:r><w:delInstrText>MERGEFIELD Name</w:delInstrText></w:r></w:del>
                <w:customXmlInsRangeEnd w:id="2" w:displacedByCustomXml="prev"/>
                <w:customXmlDelRangeEnd w:id="3"/>
                <w:customXmlMoveFromRangeEnd w:id="4"/>
                <w:customXmlMoveToRangeEnd w:id="5"/>
              </w:p>
              <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                  <w:tc><w:tcPr><w:cellIns w:id="7" w:author="Alice"/></w:tcPr><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>LockedCell</w:t></w:r></w:p></w:sdtContent></w:sdt></w:tc>
                </w:tr>
              </w:tbl>
              <w:sectPr/>
            </w:body></w:document>"#
        );
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:ins w:id="8" w:author="Alice"><w:r><w:t>ReplyEdit</w:t></w:r></w:ins></w:p></w:comment></w:comments>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let inv = RevisionInventory::scan(&pkg).unwrap();
        let kinds: Vec<RevisionKind> = inv.groups.iter().map(|g| g.primary_kind).collect();
        assert_eq!(
            kinds,
            vec![
                RevisionKind::NumberingChange,
                RevisionKind::CustomXmlInsert,
                RevisionKind::CustomXmlDelete,
                RevisionKind::CustomXmlMoveFrom,
                RevisionKind::CustomXmlMoveTo,
                RevisionKind::Deletion,
                RevisionKind::TableCellInsert,
                RevisionKind::Insertion,
            ]
        );
        assert!(inv.groups[5].atoms[0].summary_text().contains("MERGEFIELD"));
        assert!(inv.groups[6].locked, "locked SDT in cell marks cellIns locked");
        assert_eq!(
            inv.groups[7].primary_part_id,
            PartId::new("word/comments.xml").unwrap()
        );

        let no_fmt = MarkupFilter {
            show_formatting: false,
            ..MarkupFilter::default()
        };
        assert!(!inv.groups.iter().any(|g| {
            g.primary_kind == RevisionKind::NumberingChange && g.is_visible(&no_fmt)
        }));
    }
}
