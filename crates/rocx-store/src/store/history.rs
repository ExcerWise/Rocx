//! O(1) `Arc`-shared undo/redo stack, intent-scoped grouping, and composition checkpoint buffer.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{NodeId, PartId, RevisionId};
use serde::{Deserialize, Serialize};

use crate::package::OoxmlPackage;
use crate::tree::PartIndex;

/// Default maximum number of retained undo entries.
pub const DEFAULT_HISTORY_LIMIT: usize = 200;

static NEXT_HISTORY_GROUP_ID: AtomicU64 = AtomicU64::new(1);

/// Intent-scoped grouping token collapsing consecutive transactions into one undo entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HistoryGroup(pub u64);

impl HistoryGroup {
    /// Creates a token with an explicit numeric identifier.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Allocates a globally unique grouping token.
    #[must_use]
    pub fn fresh() -> Self {
        Self(NEXT_HISTORY_GROUP_ID.fetch_add(1, Ordering::Relaxed))
    }
}

/// Recorded selection caret/range associated with a transaction for undo/redo restoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SelectionMark {
    /// Paragraph [`NodeId`] holding the selection endpoint.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 start offset.
    pub start: usize,
    /// Exclusive UTF-16 end offset.
    pub end: usize,
}

/// One O(1) `Arc`-backed history entry in the undo/redo stack.
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    /// Full package snapshot captured before (undo) or after (redo) the edit.
    pub package: OoxmlPackage,
    /// Cached part index matching `package`.
    pub(crate) index: Arc<PartIndex>,
    /// Target story part tracked by this store.
    pub(crate) target_part: PartId,
    /// Revision at snapshot capture time.
    pub revision: RevisionId,
    /// Selection captured before the edit.
    pub selection_before: Option<SelectionMark>,
    /// Selection captured after the edit.
    pub selection_after: Option<SelectionMark>,
    /// Active intent group token when consecutive edits may still coalesce into this entry.
    pub group: Option<HistoryGroup>,
}

/// Buffered pre-composition state used to collapse or cancel an IME composition sequence.
#[derive(Debug, Clone)]
pub(crate) struct CompositionCheckpoint {
    pub before_package: OoxmlPackage,
    pub before_index: Arc<PartIndex>,
    pub before_target_part: PartId,
    pub before_revision: RevisionId,
    pub selection_before: Option<SelectionMark>,
    pub selection_after: Option<SelectionMark>,
    pub has_changes: bool,
}

/// Bounded undo/redo stack with intent-group coalescing and composition checkpoints.
#[derive(Debug, Clone)]
pub(crate) struct HistoryState {
    limit: usize,
    undo: VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    composition: Option<CompositionCheckpoint>,
}

impl HistoryState {
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            undo: VecDeque::new(),
            redo: Vec::new(),
            composition: None,
        }
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    #[must_use]
    pub const fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    pub fn close_open_group(&mut self) {
        if let Some(top) = self.undo.back_mut() {
            top.group = None;
        }
    }

    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }

    pub fn record_commit(&mut self, before_entry: HistoryEntry, records_history: bool) {
        if !records_history {
            self.close_open_group();
            return;
        }

        self.redo.clear();
        if let Some(comp) = self.composition.as_mut() {
            if !comp.has_changes {
                comp.has_changes = true;
                comp.selection_before = before_entry.selection_before;
            }
            comp.selection_after = before_entry.selection_after;
            return;
        }

        if let Some(group) = before_entry.group
            && let Some(top) = self.undo.back_mut()
            && top.group == Some(group)
        {
            top.selection_after = before_entry.selection_after;
            return;
        }

        self.close_open_group();
        self.push_undo_entry(before_entry);
    }

    fn push_undo_entry(&mut self, entry: HistoryEntry) {
        if self.limit == 0 {
            return;
        }
        while self.undo.len() >= self.limit {
            self.undo.pop_front();
        }
        self.undo.push_back(entry);
    }

    pub fn begin_composition(&mut self, baseline: CompositionCheckpoint) {
        self.close_open_group();
        if self.composition.is_none() {
            self.composition = Some(baseline);
        }
    }

    pub fn end_composition(&mut self) {
        let _ = self.end_composition_recorded();
    }

    pub(crate) fn end_composition_recorded(&mut self) -> bool {
        self.close_open_group();
        let Some(comp) = self.composition.take() else {
            return false;
        };
        if !comp.has_changes {
            return false;
        }
        self.push_undo_entry(HistoryEntry {
            package: comp.before_package,
            index: comp.before_index,
            target_part: comp.before_target_part,
            revision: comp.before_revision,
            selection_before: comp.selection_before,
            selection_after: comp.selection_after,
            group: None,
        });
        true
    }

    pub fn cancel_composition(&mut self) -> Option<CompositionCheckpoint> {
        self.close_open_group();
        self.composition.take().filter(|comp| comp.has_changes)
    }

    pub(crate) fn map_packages<F>(&mut self, mut f: F) -> Result<(), crate::errors::StoreError>
    where
        F: FnMut(&mut OoxmlPackage) -> Result<(), crate::errors::StoreError>,
    {
        for entry in &mut self.undo {
            f(&mut entry.package)?;
        }
        for entry in &mut self.redo {
            f(&mut entry.package)?;
        }
        if let Some(comp) = self.composition.as_mut() {
            f(&mut comp.before_package)?;
        }
        Ok(())
    }

    pub fn pop_undo_push_redo(
        &mut self,
        current_pkg: OoxmlPackage,
        current_index: Arc<PartIndex>,
        current_target_part: PartId,
        current_revision: RevisionId,
    ) -> Option<HistoryEntry> {
        self.end_composition();
        self.close_open_group();
        let mut entry = self.undo.pop_back()?;
        entry.group = None;
        self.redo.push(HistoryEntry {
            package: current_pkg,
            index: current_index,
            target_part: current_target_part,
            revision: current_revision,
            selection_before: entry.selection_before,
            selection_after: entry.selection_after,
            group: None,
        });
        Some(entry)
    }

    pub fn pop_redo_push_undo(
        &mut self,
        current_pkg: OoxmlPackage,
        current_index: Arc<PartIndex>,
        current_target_part: PartId,
        current_revision: RevisionId,
    ) -> Option<HistoryEntry> {
        self.end_composition();
        self.close_open_group();
        let mut entry = self.redo.pop()?;
        entry.group = None;
        self.push_undo_entry(HistoryEntry {
            package: current_pkg,
            index: current_index,
            target_part: current_target_part,
            revision: current_revision,
            selection_before: entry.selection_before,
            selection_after: entry.selection_after,
            group: None,
        });
        Some(entry)
    }
}
