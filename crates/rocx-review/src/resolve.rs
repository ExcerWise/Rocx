use std::collections::BTreeSet;

use rocx_contracts::{MarkupFilter, RevisionChangeId};
use rocx_store::{
    DocumentProtectionEdit, OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp,
    TreePackageStore, read_document_protection,
};
use serde::{Deserialize, Serialize};

use crate::error::ReviewError;
use crate::inventory::{ChangeGroup, RevisionInventory, is_atom_visible};

/// Summary counts produced by an atomic accept or reject resolution call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolutionReport {
    /// Number of atomic change groups accepted or rejected.
    pub resolved_groups: usize,
    /// Number of visible change groups skipped because a content control locked them.
    pub skipped_locked: usize,
    /// Number of change groups skipped because the active [`MarkupFilter`] hid them.
    pub skipped_filtered: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupVisibility {
    AllVisible,
    Partial,
    AllHidden,
}

fn classify_group_visibility(group: &ChangeGroup, filter: &MarkupFilter) -> GroupVisibility {
    let visible = group
        .atoms
        .iter()
        .filter(|atom| is_atom_visible(atom, filter))
        .count();
    if visible == 0 {
        GroupVisibility::AllHidden
    } else if visible == group.atoms.len() {
        GroupVisibility::AllVisible
    } else {
        GroupVisibility::Partial
    }
}

fn check_review_protection(pkg: &OoxmlPackage) -> Result<(), ReviewError> {
    let prot = read_document_protection(pkg);
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return Err(ReviewError::ProtectedDocument(prot.edit));
    }
    Ok(())
}

fn execute_revision_resolution(
    store: &mut TreePackageStore,
    revision_ids: BTreeSet<String>,
    accept: bool,
) -> Result<(), ReviewError> {
    let had_ids = !revision_ids.is_empty();
    let op = if accept {
        TreeDocOp::AcceptRevisionIds { revision_ids }
    } else {
        TreeDocOp::RejectRevisionIds { revision_ids }
    };
    let change = store.transact_story(StoryScope::Body, [op], TransactionOptions::interactive())?;
    if had_ids && change.touched_parts.is_empty() {
        return Err(ReviewError::InvalidInput(
            "revision resolution produced no part mutations".to_owned(),
        ));
    }
    Ok(())
}

fn resolve_single_group(
    store: &mut TreePackageStore,
    group_id: RevisionChangeId,
    filter: &MarkupFilter,
    accept: bool,
) -> Result<ResolutionReport, ReviewError> {
    check_review_protection(store.package())?;
    let inventory = RevisionInventory::scan(store.package())?;
    let group = inventory
        .group(group_id)
        .ok_or_else(|| ReviewError::RevisionNotFound(format!("change group {}", group_id.0)))?;

    match classify_group_visibility(group, filter) {
        GroupVisibility::Partial | GroupVisibility::AllHidden => {
            return Err(ReviewError::IncompleteGroup);
        }
        GroupVisibility::AllVisible => {}
    }

    if group.locked {
        return Err(ReviewError::LockedContent);
    }
    if group.revision_ids.is_empty() {
        return Err(ReviewError::InvalidInput(
            "change group has no resolvable revision IDs".to_owned(),
        ));
    }

    execute_revision_resolution(store, group.revision_ids.clone(), accept)?;
    Ok(ResolutionReport {
        resolved_groups: 1,
        skipped_locked: 0,
        skipped_filtered: 0,
    })
}

fn resolve_all_filtered(
    store: &mut TreePackageStore,
    filter: &MarkupFilter,
    accept: bool,
) -> Result<ResolutionReport, ReviewError> {
    check_review_protection(store.package())?;
    let inventory = RevisionInventory::scan(store.package())?;
    let mut target_ids = BTreeSet::new();
    let mut resolved_groups = 0usize;
    let mut skipped_locked = 0usize;
    let mut skipped_filtered = 0usize;

    for group in &inventory.groups {
        match classify_group_visibility(group, filter) {
            GroupVisibility::AllHidden => {
                skipped_filtered += 1;
            }
            GroupVisibility::Partial => {
                if group.locked {
                    skipped_locked += 1;
                } else {
                    return Err(ReviewError::IncompleteGroup);
                }
            }
            GroupVisibility::AllVisible => {
                if group.locked {
                    skipped_locked += 1;
                } else {
                    resolved_groups += 1;
                    target_ids.extend(group.revision_ids.iter().cloned());
                }
            }
        }
    }

    if resolved_groups == 0 && skipped_locked > 0 {
        return Err(ReviewError::LockedContent);
    }
    if target_ids.is_empty() {
        return Ok(ResolutionReport {
            resolved_groups: 0,
            skipped_locked,
            skipped_filtered,
        });
    }

    execute_revision_resolution(store, target_ids, accept)?;
    Ok(ResolutionReport {
        resolved_groups,
        skipped_locked,
        skipped_filtered,
    })
}

/// Atomically accepts a single change group identified by `group_id` via `store`.
pub fn accept_change_group(
    store: &mut TreePackageStore,
    group_id: RevisionChangeId,
    filter: &MarkupFilter,
) -> Result<ResolutionReport, ReviewError> {
    resolve_single_group(store, group_id, filter, true)
}

/// Atomically rejects a single change group identified by `group_id` via `store`.
pub fn reject_change_group(
    store: &mut TreePackageStore,
    group_id: RevisionChangeId,
    filter: &MarkupFilter,
) -> Result<ResolutionReport, ReviewError> {
    resolve_single_group(store, group_id, filter, false)
}

/// Atomically accepts all visible, unlocked change groups matching `filter` in one undo step.
pub fn accept_all_filtered(
    store: &mut TreePackageStore,
    filter: &MarkupFilter,
) -> Result<ResolutionReport, ReviewError> {
    resolve_all_filtered(store, filter, true)
}

/// Atomically rejects all visible, unlocked change groups matching `filter` in one undo step.
pub fn reject_all_filtered(
    store: &mut TreePackageStore,
    filter: &MarkupFilter,
) -> Result<ResolutionReport, ReviewError> {
    resolve_all_filtered(store, filter, false)
}

#[cfg(test)]
mod tests;
