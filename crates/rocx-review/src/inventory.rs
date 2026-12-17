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
            prune_unpaired_custom_xml_atoms(
                &mut ctx.atoms,
                start_idx,
                &part_moves.paired_custom_xml,
            );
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

mod record_revision_atom;
use self::record_revision_atom::{
    build_groups, collect_story_parts, prune_unpaired_custom_xml_atoms, scan_element,
};
pub(crate) use self::record_revision_atom::{is_atom_visible, resolve_author_colors};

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

#[cfg(test)]
mod tests;
