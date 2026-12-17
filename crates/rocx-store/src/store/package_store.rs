//! Package-wide multi-story transaction and unified undo/redo coordinator.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use rocx_contracts::{
    OoxmlSignatureProvider, PartId, PrivacyScrubOptions, PrivacyScrubReport, RevisionId,
};

use crate::errors::{StoreError, StoreRejection};
use crate::opc::{
    PackageKind, REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, TargetMode,
};
use crate::ops::{ImpactClass, LifecycleOp, TreeDocOp};
use crate::package::OoxmlPackage;
use crate::package_edit::{set_main_document_content_type, strip_vba_macros};
use crate::revision_view::{
    DocumentProtectionEdit, read_document_protection, read_tracking_settings,
};
use crate::store::document_store::{
    SignatureProviderSlot, TreeDocumentStore, validate_staged_package,
};
use crate::store::history::{DEFAULT_HISTORY_LIMIT, HistoryGroup, SelectionMark};
use crate::store::{ModelChange, NoteKind, StoryScope, TransactionOptions, TransactionOrigin};
use crate::styles::StyleOp;
use crate::templates::strip_attached_template;

/// Maximum editable story stores retained simultaneously by [`TreePackageStore`].
pub const DEFAULT_MAX_EDITABLE_STORY_PARTS: usize = 64;

#[derive(Debug, Clone)]
enum PackageUndoEntry {
    Story {
        scope: StoryScope,
        group: Option<HistoryGroup>,
    },
    Package {
        snapshot: OoxmlPackage,
        story: StoryScope,
        selection_before: Option<SelectionMark>,
        selection_after: Option<SelectionMark>,
    },
}

/// Package-aware coordinator owning the main body plus lazy header/footer and notes story stores.
#[derive(Debug, Clone)]
pub struct TreePackageStore {
    package: OoxmlPackage,
    body: TreeDocumentStore,
    header_footer_stores: BTreeMap<String, TreeDocumentStore>,
    notes_stores: BTreeMap<NoteKind, TreeDocumentStore>,
    comments_store: Option<TreeDocumentStore>,
    undo_order: VecDeque<PackageUndoEntry>,
    redo_order: Vec<PackageUndoEntry>,
    revision: RevisionId,
    suppress_history: bool,
    signature_provider: SignatureProviderSlot,
}

mod transact_story;

mod package_tx;

/// Atomically scrubs privacy metadata on `store` via [`LifecycleOp::ScrubPrivacyMetadata`]
/// and returns the exact [`PrivacyScrubReport`] counts.
pub fn scrub_privacy_metadata(
    store: &mut TreePackageStore,
    opts: &PrivacyScrubOptions,
    tx_opts: TransactionOptions,
) -> Result<PrivacyScrubReport, StoreRejection> {
    store.scrub_privacy_metadata(opts, tx_opts)
}

struct PackageTxSummary {
    story: StoryScope,
    dirty_nodes: Vec<rocx_contracts::NodeId>,
    created_nodes: Vec<rocx_contracts::NodeId>,
    deleted_nodes: Vec<rocx_contracts::NodeId>,
    touched_parts: Vec<PartId>,
}

fn check_protection_only(pkg: &OoxmlPackage) -> Result<(), StoreRejection> {
    let protection = read_document_protection(pkg);
    if !protection.enforced || protection.edit == DocumentProtectionEdit::None {
        return Ok(());
    }
    match protection.edit {
        DocumentProtectionEdit::None => Ok(()),
        DocumentProtectionEdit::TrackedChanges => Err(StoreRejection::TrackedChangesUnsupported),
        DocumentProtectionEdit::ReadOnly
        | DocumentProtectionEdit::Comments
        | DocumentProtectionEdit::Forms => Err(StoreRejection::DocumentProtected),
    }
}

fn apply_ooxml_save_sync(
    pkg: &mut OoxmlPackage,
    target_kind: PackageKind,
    strip_vba: bool,
    strip_attached_tpl: bool,
    strip_signatures: bool,
) -> Result<(), StoreError> {
    if strip_vba {
        let _ = strip_vba_macros(pkg)?;
    }
    if strip_attached_tpl {
        strip_attached_template(pkg)?;
    }
    if strip_signatures {
        let _ = pkg.strip_digital_signatures();
    }
    if pkg.package_kind() != target_kind {
        set_main_document_content_type(pkg, target_kind)?;
    }
    Ok(())
}

fn check_document_edit_guards(pkg: &OoxmlPackage) -> Result<(), StoreRejection> {
    let tracking = read_tracking_settings(pkg);
    if tracking.track_revisions {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    check_protection_only(pkg)
}

fn check_lifecycle_guards(pkg: &OoxmlPackage, op: &LifecycleOp) -> Result<(), StoreRejection> {
    match op {
        LifecycleOp::SetDocumentProtection { .. } => Ok(()),
        LifecycleOp::ScrubPrivacyMetadata(_) => check_protection_only(pkg),
        _ => check_document_edit_guards(pkg),
    }
}

#[cfg(test)]
mod tests;
