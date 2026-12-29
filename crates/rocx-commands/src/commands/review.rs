//! Review (`review.*`), threaded comment (`comment.*`), and document comparison (`compare.*`) commands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use base64::Engine as _;
use rocx_contracts::{
    AuthorIdentity, CommentThreadId, EngineError, MarkupFilter, MarkupViewMode,
    MergeConflictPolicy, NodeId, PartId, PrivacyScrubOptions, RedactionPdfOptions, RedactionStyle,
    RedactionTarget, RevisionChangeId, RevisionKind,
};
use rocx_io::{FormatId, ImportOptions};
use rocx_layout::CaretPosition;
use rocx_review::{
    ChangeAtom, ChangeGroup, CommentEntry, CommentService, CommentThread, CompareOptions,
    CompareStats, MAX_COMMENT_TEXT_BYTES, MergeOptions, MergeStats, ReviewError, RevisionInventory,
    RevisionNavigator, TrackedAuthoringEngine, accept_all_filtered, accept_change_group,
    compare_packages, merge_packages, reject_all_filtered, reject_change_group,
};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    DocumentProtectionEdit, NodeKind, NoteKind, OoxmlElement, OoxmlPackage, OoxmlPart,
    REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    StoreRejection, StoryScope, TargetMode, TransactionOptions, TreeDocOp, is_valid_xml_text,
    part_name_key, project_final_paragraph_text, read_document_protection,
    read_embedded_object_summary, read_tracking_settings,
};
use serde_json::{Map, Value, json};

use super::formatting::{is_xml_safe, selected_paragraphs};
use super::{
    CanExecuteState, RegisteredCommand, enabled_state, localized_disabled, obj_or_empty, opt_bool,
    opt_str, opt_u32, opt_u64, read_bounded_file, register_cmd, reject_unknown_keys, req_f64,
    req_str, req_usize, resolve_read_str, resolve_write_str, story_part, u32_to_usize,
    usize_to_u32,
};
use crate::error::CommandError;
use crate::limits::MAX_CLIPBOARD_BYTES;
use crate::search::{FindOptions, find_all};
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

const MAX_SCAN_DEPTH: usize = 256;
const MAX_REDACTION_LABEL_BYTES: usize = 256;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_review_commands(entries);
    register_comment_commands(entries);
    register_privacy_and_redaction_commands(entries);
    register_cmd(
        entries,
        "compare.documents",
        false,
        false,
        can_always,
        exec_compare_documents,
    );
    register_cmd(
        entries,
        "compare.merge3Way",
        false,
        false,
        can_always,
        exec_compare_merge_3way,
    );
}

mod review_commands;
use self::review_commands::{
    can_always, register_comment_commands, register_privacy_and_redaction_commands,
    register_review_commands,
};

mod compare_merge_3way;
use self::compare_merge_3way::{
    exec_accept_all, exec_accept_and_next, exec_accept_change, exec_comment_create,
    exec_comment_delete, exec_comment_edit, exec_comment_list_threads, exec_comment_next,
    exec_comment_prev, exec_comment_reopen, exec_comment_reply, exec_comment_resolve,
    exec_comment_toggle_pane, exec_compare_documents, exec_compare_merge_3way, exec_list_changes,
    exec_next_change, exec_prev_change, exec_reject_all, exec_reject_and_next, exec_reject_change,
    exec_toggle_reviewing_pane,
};

mod redact_rect;
use self::redact_rect::{
    apply_merge_session_handoff, can_apply_redaction, can_redact_selection, can_strip_privacy,
    encode_optional_merge_base64, exec_privacy_audit_metadata, exec_privacy_strip_metadata,
    exec_redact_add_rect, exec_redact_add_selection, exec_redact_apply_to_document,
    exec_redact_clear_marks, exec_redact_find_and_mark, exec_redact_list_marks,
    exec_redact_remove_mark, merge_descending_intervals, merge_stats_json, parse_merge_options,
    parse_redaction_style, push_replace_range_ops,
};

mod story_redact_plan;
pub(crate) use self::story_redact_plan::markup_mode_str;
use self::story_redact_plan::{
    apply_redact_plan_atomically, exec_redact_export_flattened_pdf, import_docx_for_compare,
    serialize_change_group, serialize_comment_thread, validate_comment_id_param,
    validate_comment_text_param,
};
pub(super) use self::story_redact_plan::{compare_stats_json, parse_compare_options};
pub use self::story_redact_plan::{
    find_comment_anchor_in_part, find_comment_anchor_paragraph, find_group_paragraph,
    first_paragraph_descendant, move_selection_to_part_paragraph, story_scope_for_part_id,
};

#[derive(Default)]
struct RedactPlan {
    para_ranges: BTreeMap<(StoryScope, NodeId), Vec<(usize, usize)>>,
    whole_paragraphs: BTreeSet<(StoryScope, NodeId)>,
    delete_drawings: BTreeMap<(StoryScope, NodeId), bool>,
    delete_blocks: BTreeSet<(StoryScope, NodeId)>,
    applied_marks: BTreeSet<u64>,
    skipped_rects: usize,
    unremovable_nodes: Vec<u64>,
}

impl EditorSession {
    /// Returns in-place eligibility and exclusions using the same planner as Apply.
    pub fn redaction_eligibility(&self) -> Result<(bool, usize, usize), CommandError> {
        let plan = redact_rect::build_redact_apply_plan(self, "[REDACTED]")?;
        Ok((
            !plan.is_empty_mutations(),
            plan.skipped_rects,
            plan.unremovable_nodes.len(),
        ))
    }
}

impl RedactPlan {
    fn is_empty_mutations(&self) -> bool {
        self.para_ranges.is_empty()
            && self.whole_paragraphs.is_empty()
            && self.delete_drawings.is_empty()
            && self.delete_blocks.is_empty()
    }

    fn stories(&self) -> BTreeSet<StoryScope> {
        self.para_ranges
            .keys()
            .chain(self.whole_paragraphs.iter())
            .chain(self.delete_drawings.keys())
            .chain(self.delete_blocks.iter())
            .map(|(story, _)| story.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests;
