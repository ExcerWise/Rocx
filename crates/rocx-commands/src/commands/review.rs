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

fn register_review_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "review.toggleTrackChanges",
        true,
        false,
        can_toggle_track_changes,
        exec_toggle_track_changes,
    );
    register_cmd(
        entries,
        "review.setMarkupMode",
        false,
        false,
        can_always,
        exec_set_markup_mode,
    );
    register_cmd(
        entries,
        "review.setMarkupFilter",
        false,
        false,
        can_always,
        exec_set_markup_filter,
    );
    register_cmd(
        entries,
        "review.nextChange",
        false,
        false,
        can_navigate_changes,
        exec_next_change,
    );
    register_cmd(
        entries,
        "review.prevChange",
        false,
        false,
        can_navigate_changes,
        exec_prev_change,
    );
    register_cmd(
        entries,
        "review.acceptChange",
        true,
        false,
        can_resolve_changes,
        exec_accept_change,
    );
    register_cmd(
        entries,
        "review.acceptAndNext",
        true,
        false,
        can_resolve_changes,
        exec_accept_and_next,
    );
    register_cmd(
        entries,
        "review.acceptAll",
        true,
        false,
        can_resolve_changes,
        exec_accept_all,
    );
    register_cmd(
        entries,
        "review.rejectChange",
        true,
        false,
        can_resolve_changes,
        exec_reject_change,
    );
    register_cmd(
        entries,
        "review.rejectAndNext",
        true,
        false,
        can_resolve_changes,
        exec_reject_and_next,
    );
    register_cmd(
        entries,
        "review.rejectAll",
        true,
        false,
        can_resolve_changes,
        exec_reject_all,
    );
    register_cmd(
        entries,
        "review.toggleReviewingPane",
        false,
        false,
        can_reviewing_pane,
        exec_toggle_reviewing_pane,
    );
    register_cmd(
        entries,
        "review.listChanges",
        false,
        false,
        can_always,
        exec_list_changes,
    );
    register_cmd(
        entries,
        "review.setDocumentProtection",
        true,
        false,
        can_set_document_protection,
        exec_set_document_protection,
    );
}

fn register_comment_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "comment.create",
        true,
        false,
        can_comment_create,
        exec_comment_create,
    );
    register_cmd(
        entries,
        "comment.reply",
        true,
        false,
        can_comment_mutate_existing,
        exec_comment_reply,
    );
    register_cmd(
        entries,
        "comment.edit",
        true,
        false,
        can_comment_mutate_existing,
        exec_comment_edit,
    );
    register_cmd(
        entries,
        "comment.resolve",
        true,
        false,
        can_comment_mutate_existing,
        exec_comment_resolve,
    );
    register_cmd(
        entries,
        "comment.reopen",
        true,
        false,
        can_comment_mutate_existing,
        exec_comment_reopen,
    );
    register_cmd(
        entries,
        "comment.delete",
        true,
        false,
        can_comment_mutate_existing,
        exec_comment_delete,
    );
    register_cmd(
        entries,
        "comment.next",
        false,
        false,
        can_navigate_comments,
        exec_comment_next,
    );
    register_cmd(
        entries,
        "comment.prev",
        false,
        false,
        can_navigate_comments,
        exec_comment_prev,
    );
    register_cmd(
        entries,
        "comment.togglePane",
        false,
        false,
        can_comments_pane,
        exec_comment_toggle_pane,
    );
    register_cmd(
        entries,
        "comment.listThreads",
        false,
        false,
        can_always,
        exec_comment_list_threads,
    );
}

fn register_privacy_and_redaction_commands(
    entries: &mut BTreeMap<&'static str, RegisteredCommand>,
) {
    register_cmd(
        entries,
        "privacy.auditMetadata",
        false,
        false,
        can_always,
        exec_privacy_audit_metadata,
    );
    register_cmd(
        entries,
        "privacy.stripMetadata",
        true,
        false,
        can_strip_privacy,
        exec_privacy_strip_metadata,
    );
    register_cmd(
        entries,
        "redact.addSelection",
        false,
        false,
        can_redact_selection,
        exec_redact_add_selection,
    );
    register_cmd(
        entries,
        "redact.addRect",
        false,
        false,
        can_always,
        exec_redact_add_rect,
    );
    register_cmd(
        entries,
        "redact.findAndMark",
        false,
        false,
        can_always,
        exec_redact_find_and_mark,
    );
    register_cmd(
        entries,
        "redact.listMarks",
        false,
        false,
        can_always,
        exec_redact_list_marks,
    );
    register_cmd(
        entries,
        "redact.removeMark",
        false,
        false,
        can_always,
        exec_redact_remove_mark,
    );
    register_cmd(
        entries,
        "redact.clearMarks",
        false,
        false,
        can_always,
        exec_redact_clear_marks,
    );
    register_cmd(
        entries,
        "redact.applyToDocument",
        true,
        true,
        can_apply_redaction,
        exec_redact_apply_to_document,
    );
    register_cmd(
        entries,
        "redact.exportFlattenedPdf",
        false,
        false,
        can_always,
        exec_redact_export_flattened_pdf,
    );
}

fn can_always(_session: &EditorSession) -> CanExecuteState {
    enabled_state(false)
}

fn can_reviewing_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.reviewing_pane_open())
}

fn can_comments_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.comments_pane_open())
}

fn can_set_document_protection(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    enabled_state(prot.enforced && prot.edit != DocumentProtectionEdit::None)
}

fn parse_protection_edit(raw: &str) -> Result<DocumentProtectionEdit, CommandError> {
    match raw {
        "none" | "None" => Ok(DocumentProtectionEdit::None),
        "readOnly" | "ReadOnly" => Ok(DocumentProtectionEdit::ReadOnly),
        "comments" | "Comments" => Ok(DocumentProtectionEdit::Comments),
        "trackedChanges" | "TrackedChanges" => Ok(DocumentProtectionEdit::TrackedChanges),
        "forms" | "Forms" => Ok(DocumentProtectionEdit::Forms),
        other => Err(CommandError::BadRequest(format!(
            "unsupported document protection edit mode `{other}`"
        ))),
    }
}

fn exec_set_document_protection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["edit", "enforcement", "enforced", "formattingRestrictions"],
    )?;
    let edit = parse_protection_edit(req_str(map, "edit")?)?;
    let enforcement_opt = opt_bool(map, "enforcement")?;
    let enforced_opt = opt_bool(map, "enforced")?;
    if enforcement_opt.is_some() && enforced_opt.is_some() && enforcement_opt != enforced_opt {
        return Err(CommandError::BadRequest(
            "conflicting `enforcement` and `enforced` values".to_owned(),
        ));
    }
    let enforced = enforcement_opt
        .or(enforced_opt)
        .unwrap_or(edit != DocumentProtectionEdit::None);
    if edit == DocumentProtectionEdit::None && enforced {
        return Err(CommandError::BadRequest(
            "enforced document protection requires an edit restriction other than `none`"
                .to_owned(),
        ));
    }
    let formatting_restrictions = opt_bool(map, "formattingRestrictions")?;
    let change = session.apply_lifecycle_op(
        &rocx_store::LifecycleOp::SetDocumentProtection {
            edit,
            enforced,
            formatting_restrictions,
        },
        rocx_store::TransactionOptions::interactive(),
    )?;
    if edit == DocumentProtectionEdit::None || !enforced {
        session.set_viewing_mode(false);
    }
    let prot = read_document_protection(session.package());
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "edit": prot.edit.as_wml_str(),
            "enforcement": prot.enforced,
            "enforced": prot.enforced,
            "passwordProtected": prot.password,
        }),
    ))
}

fn can_toggle_track_changes(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
            DocumentProtectionEdit::None => {}
        }
    }
    enabled_state(read_tracking_settings(session.package()).track_revisions)
}

fn can_navigate_changes(session: &EditorSession) -> CanExecuteState {
    let Ok(inv) = session.cached_revision_inventory() else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    let filter = session.markup_filter();
    if inv.groups.iter().any(|g| g.is_visible(filter)) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noReviewChanges")
    }
}

fn can_resolve_changes(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
            DocumentProtectionEdit::None => {}
        }
    }
    let Ok(inv) = session.cached_revision_inventory() else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    let filter = session.markup_filter();
    let visible: Vec<&ChangeGroup> = inv.groups.iter().filter(|g| g.is_visible(filter)).collect();
    if visible.is_empty() {
        return localized_disabled(session, "disabledReason.noReviewChanges");
    }
    if visible.iter().all(|g| g.locked) {
        return localized_disabled(session, "disabledReason.reviewLockedChanges");
    }
    enabled_state(false)
}

fn can_comment_create(session: &EditorSession) -> CanExecuteState {
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    if session
        .find_story_element(story, ordered.start.paragraph_id)
        .is_none()
    {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::ReadOnly => {
                return localized_disabled(session, "disabledReason.viewing");
            }
            DocumentProtectionEdit::Forms => {
                if story != &StoryScope::Body
                    || !body_paragraph_disables_forms_protection(
                        session.package(),
                        ordered.start.paragraph_id,
                    )
                {
                    return localized_disabled(session, "disabledReason.viewing");
                }
            }
            DocumentProtectionEdit::None
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::TrackedChanges => {}
        }
    }
    enabled_state(false)
}

fn body_paragraph_disables_forms_protection(pkg: &OoxmlPackage, paragraph_id: NodeId) -> bool {
    let main_part = pkg.main_part();
    let Some(body) = main_part
        .root
        .children
        .iter()
        .filter_map(|c| c.as_element())
        .find(|e| e.is_wml("body"))
    else {
        return false;
    };
    let mut seen = false;
    let mut found = None;
    scan_section_after_anchor(body, paragraph_id, false, &mut seen, &mut found, 0);
    let sect = found.or_else(|| {
        body.children
            .iter()
            .filter_map(|c| c.as_element())
            .find(|e| e.is_wml("sectPr"))
            .map(std::sync::Arc::as_ref)
    });
    sect.is_some_and(|s| {
        s.children
            .iter()
            .filter_map(|c| c.as_element())
            .find(|e| e.is_wml("formProt"))
            .is_some_and(|fp| {
                fp.wml_attr("val")
                    .is_some_and(|v| matches!(v, "0" | "false" | "off"))
            })
    })
}

fn scan_section_after_anchor<'a>(
    elem: &'a OoxmlElement,
    anchor_id: NodeId,
    in_table: bool,
    seen: &mut bool,
    found: &mut Option<&'a OoxmlElement>,
    depth: usize,
) {
    if depth > MAX_SCAN_DEPTH
        || found.is_some()
        || elem.kind == NodeKind::Drawing
        || elem.is_wml("txbxContent")
    {
        return;
    }
    if elem.id == anchor_id {
        *seen = true;
    }
    let next_in_table = in_table || elem.kind == NodeKind::Table;
    if elem.kind == NodeKind::Paragraph {
        if !*seen {
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    scan_section_after_anchor(ce, anchor_id, next_in_table, seen, found, depth + 1);
                }
            }
        }
        if *seen
            && !in_table
            && let Some(sect) = elem
                .children
                .iter()
                .filter_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
                .flat_map(|ppr| ppr.children.iter().filter_map(|c| c.as_element()))
                .find(|e| e.is_wml("sectPr"))
        {
            *found = Some(sect);
        }
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_section_after_anchor(ce, anchor_id, next_in_table, seen, found, depth + 1);
        }
    }
}

fn can_comment_mutate_existing(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Forms
        )
    {
        return localized_disabled(session, "disabledReason.viewing");
    }
    if !session.cached_has_comments() {
        return localized_disabled(session, "disabledReason.noComments");
    }
    enabled_state(false)
}

fn can_navigate_comments(session: &EditorSession) -> CanExecuteState {
    if !session.cached_has_comments() {
        return localized_disabled(session, "disabledReason.noComments");
    }
    enabled_state(false)
}

fn exec_toggle_track_changes(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["enabled"])?;
    let current = session.is_tracked_authoring();
    let target = opt_bool(map, "enabled")?.unwrap_or(!current);
    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();

    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        TrackedAuthoringEngine::set_track_revisions(store, target)?;
        Ok(((), None))
    })?;

    let changed = session.store().revision() != rev_before;
    Ok((
        changed,
        json!({
            "enabled": target,
            "trackRevisions": session.is_tracked_authoring(),
        }),
    ))
}

fn exec_set_markup_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let next = match req_str(map, "mode")? {
        "allMarkup" => MarkupViewMode::AllMarkup,
        "simpleMarkup" => MarkupViewMode::SimpleMarkup,
        "noMarkup" => MarkupViewMode::NoMarkup,
        "original" => MarkupViewMode::Original,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported markup mode `{other}`"
            )));
        }
    };
    let prev = session.markup_mode();
    session.set_markup_mode(next);
    Ok((prev != next, json!({ "mode": markup_mode_str(next) })))
}

fn exec_set_markup_filter(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "showInsertionsDeletions",
            "showFormatting",
            "showComments",
            "hiddenAuthors",
        ],
    )?;
    let mut next = session.markup_filter().clone();
    if let Some(val) = opt_bool(map, "showInsertionsDeletions")? {
        next.show_insertions_deletions = val;
    }
    if let Some(val) = opt_bool(map, "showFormatting")? {
        next.show_formatting = val;
    }
    if let Some(val) = opt_bool(map, "showComments")? {
        next.show_comments = val;
    }
    if let Some(hidden) = parse_opt_hidden_authors(map)? {
        next.hidden_authors = hidden;
    }
    let prev_filter = session.markup_filter().clone();
    let prev_active = session.active_change_id();
    session.set_markup_filter(next.clone());
    if let Some(active) = prev_active
        && RevisionInventory::scan(session.package())
            .is_ok_and(|inv| !inv.group(active).is_some_and(|g| g.is_visible(&next)))
    {
        session.set_active_change_id(None);
    }
    let changed = next != prev_filter || session.active_change_id() != prev_active;
    Ok((
        changed,
        json!({
            "showInsertionsDeletions": next.show_insertions_deletions,
            "showFormatting": next.show_formatting,
            "showComments": next.show_comments,
            "hiddenAuthors": next.hidden_authors,
        }),
    ))
}

fn parse_opt_hidden_authors(
    map: &Map<String, Value>,
) -> Result<Option<BTreeSet<String>>, CommandError> {
    let Some(raw) = map.get("hiddenAuthors") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw.as_array().ok_or_else(|| {
        CommandError::BadRequest("`hiddenAuthors` must be a string array".to_owned())
    })?;
    if arr.len() > MarkupFilter::MAX_HIDDEN_AUTHORS {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!(
                "hiddenAuthors exceeds {} entries",
                MarkupFilter::MAX_HIDDEN_AUTHORS
            ),
        )));
    }
    let mut authors = BTreeSet::new();
    for item in arr {
        let name = item.as_str().ok_or_else(|| {
            CommandError::BadRequest("`hiddenAuthors` entries must be strings".to_owned())
        })?;
        if name.len() > AuthorIdentity::MAX_NAME_BYTES {
            return Err(CommandError::BadRequest(format!(
                "hidden author name exceeds {} bytes",
                AuthorIdentity::MAX_NAME_BYTES
            )));
        }
        if name.chars().any(char::is_control) {
            return Err(CommandError::BadRequest(
                "hidden author name cannot contain control characters".to_owned(),
            ));
        }
        authors.insert(name.to_owned());
    }
    Ok(Some(authors))
}

fn exec_next_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_change(session, params, true)
}

fn exec_prev_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_change(session, params, false)
}

fn exec_step_change(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let inv = RevisionInventory::scan(session.package())?;
    let filter = session.markup_filter();
    let prev_id = session.active_change_id();
    let sel_before = session.selection().clone();

    let mut nav = RevisionNavigator::with_current(prev_id);
    let target = if forward {
        nav.next(&inv, filter)
    } else {
        nav.prev(&inv, filter)
    }
    .cloned()
    .ok_or_else(|| {
        CommandError::Review(ReviewError::RevisionNotFound("none visible".to_owned()))
    })?;

    session.set_active_change_id(Some(target.group_id));
    if let Some((part_id, para_id)) = find_group_paragraph(session.package(), &target) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    let changed = prev_id != Some(target.group_id) || session.selection() != &sel_before;
    let color = inv
        .author_colors
        .get(&target.author)
        .copied()
        .unwrap_or_default();
    Ok((
        changed,
        json!({
            "groupId": target.group_id.0,
            "group": serialize_change_group(&target, color.index(), true),
        }),
    ))
}

fn exec_accept_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, true, false)
}

fn exec_accept_and_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, true, true)
}

fn exec_reject_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, false, false)
}

fn exec_reject_and_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, false, true)
}

fn resolve_target_group_id(
    session: &EditorSession,
    inv: &RevisionInventory,
    explicit_gid: Option<RevisionChangeId>,
) -> Result<RevisionChangeId, CommandError> {
    if let Some(gid) = explicit_gid {
        return Ok(gid);
    }
    if let Some(active) = session.active_change_id()
        && inv
            .group(active)
            .is_some_and(|g| g.is_visible(session.markup_filter()))
    {
        return Ok(active);
    }
    inv.next_group(None, session.markup_filter())
        .map(|g| g.group_id)
        .ok_or_else(|| {
            CommandError::Review(ReviewError::RevisionNotFound(
                "no visible changes".to_owned(),
            ))
        })
}

fn exec_resolve_single(
    session: &mut EditorSession,
    params: &Value,
    accept: bool,
    advance: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["groupId"])?;
    let explicit_gid = opt_u64(map, "groupId")?.map(RevisionChangeId);

    let filter = session.markup_filter().clone();
    let inv_before = RevisionInventory::scan(session.package())?;
    let target_id = resolve_target_group_id(session, &inv_before, explicit_gid)?;
    let next_candidate = if advance {
        inv_before
            .next_group(Some(target_id), &filter)
            .map(|g| g.group_id)
            .filter(|&id| id != target_id)
    } else {
        None
    };

    let selection_before = Some(session.final_selection_mark());
    let report = session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let rep = if accept {
            accept_change_group(store, target_id, &filter)?
        } else {
            reject_change_group(store, target_id, &filter)?
        };
        Ok((rep, None))
    })?;

    advance_or_clear_active_change(session, &filter, advance, next_candidate)?;
    Ok((
        report.resolved_groups > 0,
        json!({
            "resolvedGroups": report.resolved_groups,
            "skippedLocked": report.skipped_locked,
            "skippedFiltered": report.skipped_filtered,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

fn advance_or_clear_active_change(
    session: &mut EditorSession,
    filter: &MarkupFilter,
    advance: bool,
    next_candidate: Option<RevisionChangeId>,
) -> Result<(), CommandError> {
    if !advance {
        session.clear_stale_review_ids();
        session.normalize_selection_after_mutation();
        return Ok(());
    }
    let inv_after = RevisionInventory::scan(session.package())?;
    let next_group = next_candidate
        .and_then(|id| inv_after.group(id))
        .filter(|g| g.is_visible(filter))
        .or_else(|| inv_after.next_group(None, filter))
        .cloned();
    session.set_active_change_id(next_group.as_ref().map(|g| g.group_id));
    if let Some(next) = next_group
        && let Some((part_id, para_id)) = find_group_paragraph(session.package(), &next)
    {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    } else {
        session.normalize_selection_after_mutation();
    }
    Ok(())
}

fn exec_accept_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_all(session, params, true)
}

fn exec_reject_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_all(session, params, false)
}

fn exec_resolve_all(
    session: &mut EditorSession,
    params: &Value,
    accept: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let filter = session.markup_filter().clone();
    let selection_before = Some(session.final_selection_mark());
    let report = session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let rep = if accept {
            accept_all_filtered(store, &filter)?
        } else {
            reject_all_filtered(store, &filter)?
        };
        Ok((rep, None))
    })?;

    session.clear_stale_review_ids();
    session.normalize_selection_after_mutation();
    Ok((
        report.resolved_groups > 0,
        json!({
            "resolvedGroups": report.resolved_groups,
            "skippedLocked": report.skipped_locked,
            "skippedFiltered": report.skipped_filtered,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

fn exec_toggle_reviewing_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.reviewing_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_reviewing_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

fn exec_list_changes(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let inv = RevisionInventory::scan(session.package())?;
    let filter = session.markup_filter();
    let changes: Vec<Value> = inv
        .groups
        .iter()
        .map(|g| {
            let color = inv
                .author_colors
                .get(&g.author)
                .copied()
                .unwrap_or_default();
            serialize_change_group(g, color.index(), g.is_visible(filter))
        })
        .collect();
    let author_colors: BTreeMap<&str, u8> = inv
        .author_colors
        .iter()
        .map(|(k, v)| (k.as_str(), v.index()))
        .collect();
    Ok((
        false,
        json!({
            "changes": changes,
            "reviewers": inv.reviewers,
            "authorColors": author_colors,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

fn exec_comment_create(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["text"])?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let para_id = ordered.start.paragraph_id;
    let (start_final, end_final) = resolve_comment_final_span(session, &story, &ordered)?;

    let cfg = session.authoring_config();
    let selection_before = Some(session.final_selection_mark());
    let comment_id = session.with_atomic_package_undo(story, selection_before, |store| {
        let cid = CommentService::create_comment(
            store,
            &part_id,
            para_id,
            start_final,
            end_final,
            text,
            &cfg,
        )?;
        Ok((cid, None))
    })?;
    session.set_active_comment_id(Some(comment_id.clone()));
    if session.markup_mode() == MarkupViewMode::NoMarkup {
        session.set_markup_mode(MarkupViewMode::SimpleMarkup);
    }
    Ok((true, json!({ "commentId": comment_id })))
}

fn resolve_comment_final_span(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &crate::selection::OrderedSelection,
) -> Result<(usize, usize), CommandError> {
    let para_id = ordered.start.paragraph_id;
    let start_proj = u32_to_usize(ordered.start.utf16_offset);
    if para_id == ordered.end.paragraph_id {
        let end_proj = u32_to_usize(ordered.end.utf16_offset);
        if start_proj < end_proj {
            let ranges = session.projected_to_final_ranges(story, para_id, start_proj, end_proj);
            if let (Some(first), Some(last)) = (ranges.first(), ranges.last()) {
                return Ok((first.0, last.1.max(first.0)));
            }
        }
        let start = session.projected_to_final_caret(story, para_id, start_proj);
        let end = session
            .projected_to_final_caret(story, para_id, end_proj)
            .max(start);
        return Ok((start, end));
    }
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, para_id).ok_or(StoreRejection::NodeNotFound)?;
    let final_len = project_final_paragraph_text(para).encode_utf16().count();
    let proj_len = session.project_paragraph_text(para).encode_utf16().count();
    let start = if start_proj < proj_len {
        let ranges = session.projected_to_final_ranges(story, para_id, start_proj, proj_len);
        ranges.first().map_or_else(
            || session.projected_to_final_after(story, para_id, start_proj),
            |r| r.0,
        )
    } else {
        session.projected_to_final_after(story, para_id, start_proj)
    };
    Ok((start, final_len.max(start)))
}

fn exec_comment_reply(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["parentCommentId", "text"])?;
    let parent_id = req_str(map, "parentCommentId")?;
    validate_comment_id_param(parent_id, "parentCommentId")?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let cfg = session.authoring_config();
    let selection_before = Some(session.final_selection_mark());
    let reply_id =
        session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
            let rid = CommentService::reply_to_comment(store, parent_id, text, &cfg)?;
            Ok((rid, None))
        })?;
    session.set_active_comment_id(Some(reply_id.clone()));
    Ok((
        true,
        json!({ "commentId": reply_id, "parentCommentId": parent_id }),
    ))
}

fn exec_comment_edit(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId", "text"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::edit_comment(store, comment_id, text)?;
        Ok(((), None))
    })?;
    let changed = session.store().revision() != rev_before;
    Ok((changed, json!({ "commentId": comment_id })))
}

fn exec_comment_resolve(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_comment_set_done(session, params, true)
}

fn exec_comment_reopen(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_comment_set_done(session, params, false)
}

fn exec_comment_set_done(
    session: &mut EditorSession,
    params: &Value,
    done: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::set_thread_done(store, comment_id, done)?;
        Ok(((), None))
    })?;
    let changed = session.store().revision() != rev_before;
    Ok((changed, json!({ "commentId": comment_id, "done": done })))
}

fn exec_comment_delete(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::delete_comment_or_thread(store, comment_id)?;
        Ok(((), None))
    })?;
    session.clear_stale_review_ids();
    session.normalize_selection_after_mutation();
    let changed = session.store().revision() != rev_before;
    Ok((
        changed,
        json!({
            "commentId": comment_id,
            "activeCommentId": session.active_comment_id(),
        }),
    ))
}

fn exec_comment_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_comment(session, params, true)
}

fn exec_comment_prev(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_comment(session, params, false)
}

fn exec_step_comment(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let layout_opt = session.cached_layout().cloned();
    let threads = CommentService::list_threads(session.package(), layout_opt.as_deref())?;
    if threads.is_empty() {
        return Err(CommandError::Review(ReviewError::CommentNotFound(
            "no comments in document".to_owned(),
        )));
    }

    let prev_id = session.active_comment_id().map(str::to_owned);
    let sel_before = session.selection().clone();
    let next_idx = pick_next_thread_index(&threads, prev_id.as_deref(), forward);
    let target = &threads[next_idx];
    session.set_active_comment_id(Some(target.root.id.clone()));

    if let Some((part_id, para_id)) = find_comment_anchor_paragraph(
        session.package(),
        &target.root.id,
        target.anchored_part.as_ref(),
    ) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    let changed =
        prev_id.as_deref() != Some(target.root.id.as_str()) || session.selection() != &sel_before;
    Ok((
        changed,
        json!({
            "commentId": target.root.id,
            "thread": serialize_comment_thread(target),
        }),
    ))
}

fn pick_next_thread_index(threads: &[CommentThread], active: Option<&str>, forward: bool) -> usize {
    let current_idx = active.and_then(|cur| {
        threads
            .iter()
            .position(|t| t.root.id == cur || t.replies.iter().any(|r| r.id == cur))
    });
    match (current_idx, forward) {
        (None, true) => 0,
        (None, false) => threads.len() - 1,
        (Some(idx), true) => (idx + 1) % threads.len(),
        (Some(idx), false) => {
            if idx == 0 {
                threads.len() - 1
            } else {
                idx - 1
            }
        }
    }
}

fn exec_comment_toggle_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.comments_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_comments_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

fn exec_comment_list_threads(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let layout = session.ensure_layout_arc()?;
    let threads = CommentService::list_threads(session.package(), Some(&layout))?;
    let serialized: Vec<Value> = threads.iter().map(serialize_comment_thread).collect();
    Ok((
        false,
        json!({
            "threads": serialized,
            "activeCommentId": session.active_comment_id(),
        }),
    ))
}

fn exec_compare_documents(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "originalPath",
            "revisedPath",
            "author",
            "compareFormatting",
            "compareTables",
            "compareHeadersFooters",
            "compareNotes",
            "outputPath",
        ],
    )?;
    let raw_orig = req_str(map, "originalPath")?;
    let raw_rev = req_str(map, "revisedPath")?;
    let opts = parse_compare_options(session, map)?;
    let raw_out = opt_str(map, "outputPath")?;

    let orig_path = resolve_read_str(session, raw_orig)?;
    let rev_path = resolve_read_str(session, raw_rev)?;
    if let Some(out_str) = raw_out {
        let _ = resolve_write_str(session, out_str)?;
    }

    let limits = *session.resource_limits();
    let orig_bytes = read_bounded_file(&orig_path, limits.max_package_bytes)?;
    let rev_bytes = read_bounded_file(&rev_path, limits.max_package_bytes)?;
    let orig_pkg = import_docx_for_compare(session, &orig_path, &orig_bytes, limits)?;
    let rev_pkg = import_docx_for_compare(session, &rev_path, &rev_bytes, limits)?;

    let outcome = compare_packages(&orig_pkg, &rev_pkg, &opts)?;
    let written_path = if let Some(out_str) = raw_out {
        let out_bytes = outcome.package.to_bytes()?;
        Some(super::io_ops::write_document_bytes(
            session.sandbox(),
            Path::new(out_str.trim()),
            &out_bytes,
        )?)
    } else {
        None
    };

    session.set_pending_compare_package(Some(outcome.package));
    Ok((
        false,
        compare_stats_json(&outcome.stats, written_path.as_deref()),
    ))
}

fn exec_compare_merge_3way(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "basePath",
            "oursPath",
            "theirsPath",
            "outputPath",
            "conflictPolicy",
            "oursAuthor",
            "theirsAuthor",
            "compareFormatting",
            "compareTables",
            "compareHeadersFooters",
            "compareNotes",
            "mergeComments",
            "returnBase64",
            "activatePreview",
        ],
    )?;
    let base_path = resolve_read_str(session, req_str(map, "basePath")?)?;
    let ours_path = resolve_read_str(session, req_str(map, "oursPath")?)?;
    let theirs_path = resolve_read_str(session, req_str(map, "theirsPath")?)?;
    let raw_out = opt_str(map, "outputPath")?;
    if let Some(out_str) = raw_out {
        let _ = resolve_write_str(session, out_str)?;
    }

    let opts = parse_merge_options(session, map)?;
    let return_base64 = opt_bool(map, "returnBase64")?.unwrap_or(raw_out.is_none());
    let activate_preview = opt_bool(map, "activatePreview")?.unwrap_or(false);

    let limits = *session.resource_limits();
    let base_pkg = load_docx_for_compare(session, &base_path, limits)?;
    let ours_pkg = load_docx_for_compare(session, &ours_path, limits)?;
    let theirs_pkg = load_docx_for_compare(session, &theirs_path, limits)?;

    let outcome = merge_packages(&base_pkg, &ours_pkg, &theirs_pkg, &opts)?;
    let need_bytes = raw_out.is_some() || return_base64;
    let merged_bytes = if need_bytes {
        Some(outcome.package.to_bytes()?)
    } else {
        None
    };

    let written_path = if let (Some(out_str), Some(bytes)) = (raw_out, merged_bytes.as_deref()) {
        Some(super::io_ops::write_document_bytes(
            session.sandbox(),
            Path::new(out_str.trim()),
            bytes,
        )?)
    } else {
        None
    };

    let docx_base64 = encode_optional_merge_base64(return_base64, merged_bytes.as_deref())?;
    let changed = apply_merge_session_handoff(
        session,
        outcome.package,
        written_path.as_deref(),
        activate_preview,
    )?;

    Ok((
        changed,
        merge_stats_json(
            &outcome.stats,
            opts.conflict_policy,
            written_path.as_deref(),
            docx_base64,
            activate_preview,
        ),
    ))
}

fn load_docx_for_compare(
    session: &EditorSession,
    path: &Path,
    limits: rocx_contracts::ResourceLimits,
) -> Result<OoxmlPackage, CommandError> {
    let bytes = read_bounded_file(path, limits.max_package_bytes)?;
    import_docx_for_compare(session, path, &bytes, limits)
}

fn encode_optional_merge_base64(
    return_base64: bool,
    merged_bytes: Option<&[u8]>,
) -> Result<Option<String>, CommandError> {
    if !return_base64 {
        return Ok(None);
    }
    let Some(bytes) = merged_bytes else {
        return Ok(None);
    };
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "merged package base64 exceeds {MAX_CLIPBOARD_BYTES} byte limit"
        )));
    }
    Ok(Some(
        base64::engine::general_purpose::STANDARD.encode(bytes),
    ))
}

fn apply_merge_session_handoff(
    session: &mut EditorSession,
    package: OoxmlPackage,
    written_path: Option<&Path>,
    activate_preview: bool,
) -> Result<bool, CommandError> {
    if !activate_preview {
        session.set_pending_compare_package(Some(package));
        return Ok(false);
    }
    let display_name = written_path
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned());
    session.replace_loaded_document(
        package,
        written_path.map(Path::to_path_buf),
        display_name,
        FormatId::Docx,
        false,
        Vec::new(),
    )?;
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    Ok(true)
}

fn parse_merge_options(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<MergeOptions, CommandError> {
    let conflict_policy = match opt_str(map, "conflictPolicy")? {
        Some(raw) => MergeConflictPolicy::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported conflictPolicy `{raw}`"))
        })?,
        None => MergeConflictPolicy::KeepBothAsTracked,
    };
    let ours_author = match opt_str(map, "oursAuthor")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => AuthorIdentity {
            name: "Ours".to_owned(),
            initials: "O".to_owned(),
        },
    };
    let theirs_author = match opt_str(map, "theirsAuthor")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => AuthorIdentity {
            name: "Theirs".to_owned(),
            initials: "T".to_owned(),
        },
    };
    Ok(MergeOptions {
        conflict_policy,
        ours_author,
        theirs_author,
        date_override: session.date_override().map(str::to_owned),
        compare_formatting: opt_bool(map, "compareFormatting")?.unwrap_or(true),
        compare_tables: opt_bool(map, "compareTables")?.unwrap_or(true),
        compare_headers_footers: opt_bool(map, "compareHeadersFooters")?.unwrap_or(true),
        compare_notes: opt_bool(map, "compareNotes")?.unwrap_or(true),
        merge_comments: opt_bool(map, "mergeComments")?.unwrap_or(true),
    })
}

fn merge_stats_json(
    stats: &MergeStats,
    conflict_policy: MergeConflictPolicy,
    output_path: Option<&Path>,
    docx_base64: Option<String>,
    activated_preview: bool,
) -> Value {
    json!({
        "oursInsertedBlocks": stats.ours_inserted_blocks,
        "theirsInsertedBlocks": stats.theirs_inserted_blocks,
        "oursDeletedBlocks": stats.ours_deleted_blocks,
        "theirsDeletedBlocks": stats.theirs_deleted_blocks,
        "modifiedParagraphs": stats.modified_paragraphs,
        "modifiedTables": stats.modified_tables,
        "conflictCount": stats.conflict_count,
        "mergedComments": stats.merged_comments,
        "conflictPolicy": conflict_policy.as_id_str(),
        "outputPath": output_path.map(|p| p.to_string_lossy().into_owned()),
        "docxBase64": docx_base64,
        "activatedPreview": activated_preview,
    })
}

fn can_strip_privacy(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
            DocumentProtectionEdit::None => {}
        }
    }
    enabled_state(false)
}

fn exec_privacy_audit_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let report = session.audit_privacy_metadata();
    Ok((
        false,
        json!({
            "hasFindings": report.has_findings(),
            "hasCoreMetadata": report.has_core_metadata,
            "author": report.author,
            "lastSavedBy": report.last_saved_by,
            "company": report.company,
            "customPropertyCount": report.custom_property_count,
            "commentCount": report.comment_count,
            "revisionCount": report.revision_count,
            "rsidCount": report.rsid_count,
            "hasPrinterSettings": report.has_printer_settings,
            "imagesWithMetadata": report.images_with_metadata,
            "peopleCount": report.people_count,
        }),
    ))
}

fn parse_privacy_scrub_options(
    map: &Map<String, Value>,
) -> Result<PrivacyScrubOptions, CommandError> {
    let allowed = [
        "all",
        "stripCoreProperties",
        "stripAppProperties",
        "stripCustomProperties",
        "stripComments",
        "acceptAndStripRevisions",
        "stripRsids",
        "stripPrinterAndAuthorSettings",
        "stripImageMetadata",
    ];
    reject_unknown_keys(map, &allowed)?;
    let explicit_toggle = allowed[1..].iter().any(|k| map.contains_key(*k));
    let mut opts = match opt_bool(map, "all")? {
        Some(true) => PrivacyScrubOptions::all(),
        Some(false) => PrivacyScrubOptions::default(),
        None if !explicit_toggle => PrivacyScrubOptions::all(),
        None => PrivacyScrubOptions::default(),
    };
    if let Some(v) = opt_bool(map, "stripCoreProperties")? {
        opts.strip_core_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripAppProperties")? {
        opts.strip_app_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripCustomProperties")? {
        opts.strip_custom_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripComments")? {
        opts.strip_comments = v;
    }
    if let Some(v) = opt_bool(map, "acceptAndStripRevisions")? {
        opts.accept_and_strip_revisions = v;
    }
    if let Some(v) = opt_bool(map, "stripRsids")? {
        opts.strip_rsids = v;
    }
    if let Some(v) = opt_bool(map, "stripPrinterAndAuthorSettings")? {
        opts.strip_printer_and_author_settings = v;
    }
    if let Some(v) = opt_bool(map, "stripImageMetadata")? {
        opts.strip_image_metadata = v;
    }
    Ok(opts)
}

fn exec_privacy_strip_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let opts = parse_privacy_scrub_options(map)?;
    let rev_before = session.store().revision();
    let report = session.scrub_privacy_metadata(&opts, TransactionOptions::interactive())?;
    let changed = session.store().revision() != rev_before;
    Ok((
        changed,
        json!({
            "clearedCoreFields": report.cleared_core_fields,
            "clearedAppFields": report.cleared_app_fields,
            "removedCustomProperties": report.removed_custom_properties,
            "removedComments": report.removed_comments,
            "resolvedRevisions": report.resolved_revisions,
            "strippedRsids": report.stripped_rsids,
            "removedPrinterSettings": report.removed_printer_settings,
            "scrubbedImages": report.scrubbed_images,
            "removedPeople": report.removed_people,
        }),
    ))
}

fn can_redact_selection(session: &EditorSession) -> CanExecuteState {
    let sel = session.selection();
    if !sel.is_collapsed() || sel.selected_drawing().is_some() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_apply_redaction(session: &EditorSession) -> CanExecuteState {
    if session.redaction_marks().is_empty() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

fn parse_redaction_style(raw: Option<&str>) -> Result<RedactionStyle, CommandError> {
    match raw {
        None => Ok(RedactionStyle::Black),
        Some(s) => RedactionStyle::from_id_str(s)
            .ok_or_else(|| CommandError::BadRequest(format!("unsupported redaction style `{s}`"))),
    }
}

fn parse_redaction_label(map: &Map<String, Value>) -> Result<Option<String>, CommandError> {
    let Some(raw) = opt_str(map, "label")? else {
        return Ok(None);
    };
    if raw.len() > MAX_REDACTION_LABEL_BYTES || !is_xml_safe(raw) {
        return Err(CommandError::BadRequest(format!(
            "redaction label must be valid text <= {MAX_REDACTION_LABEL_BYTES} bytes"
        )));
    }
    Ok(Some(raw.to_owned()))
}

fn serialize_redaction_mark(mark: &rocx_contracts::RedactionMark) -> Value {
    let target = match &mark.target {
        RedactionTarget::ParagraphRange {
            part_id,
            paragraph_id,
            utf16_start,
            utf16_end,
        } => json!({
            "kind": "paragraphRange",
            "partId": part_id.as_str(),
            "paragraphId": paragraph_id.0,
            "utf16Start": utf16_start,
            "utf16End": utf16_end,
        }),
        RedactionTarget::BlockNode { part_id, node_id } => json!({
            "kind": "blockNode",
            "partId": part_id.as_str(),
            "nodeId": node_id.0,
        }),
        RedactionTarget::PageRect {
            page_index,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
        } => json!({
            "kind": "pageRect",
            "pageIndex": page_index,
            "xPt": x_pt,
            "yPt": y_pt,
            "widthPt": width_pt,
            "heightPt": height_pt,
        }),
    };
    json!({
        "id": mark.id,
        "style": mark.style.as_id_str(),
        "label": mark.label,
        "target": target,
    })
}

fn exec_redact_add_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["style", "label"])?;
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;
    let targets = collect_selection_redaction_targets(session)?;
    let items = targets
        .into_iter()
        .map(|target| (target, style, label.clone()))
        .collect();
    let added = session.add_redaction_marks_batch(items)?;
    let marks_json: Vec<Value> = added.iter().map(serialize_redaction_mark).collect();
    Ok((
        !added.is_empty(),
        json!({
            "mark": marks_json.first().cloned(),
            "marks": marks_json,
            "addedCount": added.len(),
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

fn collect_selection_redaction_targets(
    session: &EditorSession,
) -> Result<Vec<RedactionTarget>, CommandError> {
    let sel = session.selection();
    let story = sel.story().clone();
    let part_id = super::story_part_and_id(session.package(), &story)
        .map(|(pid, _)| pid)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        return Ok(vec![RedactionTarget::BlockNode {
            part_id,
            node_id: drawing_id,
        }]);
    }
    if sel.is_collapsed() {
        return Err(CommandError::BadRequest(
            "redact.addSelection requires a non-collapsed selection or selected drawing".to_owned(),
        ));
    }
    let ordered = session.ordered_selection();
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        return Ok(vec![RedactionTarget::ParagraphRange {
            part_id,
            paragraph_id: ordered.start.paragraph_id,
            utf16_start: ordered.start.utf16_offset,
            utf16_end: ordered.end.utf16_offset,
        }]);
    }
    collect_multi_para_redaction_targets(session, &story, &part_id, &ordered)
}

fn collect_multi_para_redaction_targets(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    ordered: &crate::selection::OrderedSelection,
) -> Result<Vec<RedactionTarget>, CommandError> {
    let pids = selected_paragraphs(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut targets = Vec::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let proj_len = usize_to_u32(session.project_paragraph_text(para).encode_utf16().count())?;
        let (start, end) = if idx == 0 {
            (ordered.start.utf16_offset.min(proj_len), proj_len)
        } else if idx + 1 == pids.len() {
            (0, ordered.end.utf16_offset.min(proj_len))
        } else {
            (0, proj_len)
        };
        if start < end {
            targets.push(RedactionTarget::ParagraphRange {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_start: start,
                utf16_end: end,
            });
        } else if idx > 0 && idx + 1 < pids.len() {
            targets.push(RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: pid,
            });
        }
    }
    if targets.is_empty() {
        return Err(CommandError::BadRequest(
            "redact.addSelection found no non-empty range to mark".to_owned(),
        ));
    }
    Ok(targets)
}

fn exec_redact_add_rect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "pageIndex",
            "xPt",
            "yPt",
            "widthPt",
            "heightPt",
            "style",
            "label",
        ],
    )?;
    let page_index = req_usize(map, "pageIndex")?;
    let x_pt = req_f64(map, "xPt")?;
    let y_pt = req_f64(map, "yPt")?;
    let width_pt = req_f64(map, "widthPt")?;
    let height_pt = req_f64(map, "heightPt")?;
    if !x_pt.is_finite()
        || !y_pt.is_finite()
        || !width_pt.is_finite()
        || !height_pt.is_finite()
        || x_pt < 0.0
        || y_pt < 0.0
        || width_pt <= 0.0
        || height_pt <= 0.0
    {
        return Err(CommandError::BadRequest(
            "redaction rectangle coordinates must be finite with positive size".to_owned(),
        ));
    }
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;
    let mark = session.add_redaction_mark(
        RedactionTarget::PageRect {
            page_index,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
        },
        style,
        label,
    )?;
    Ok((
        true,
        json!({
            "mark": serialize_redaction_mark(&mark),
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

fn exec_redact_find_and_mark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["query", "matchCase", "wholeWord", "style", "label"])?;
    let query = req_str(map, "query")?;
    if query.is_empty() {
        return Err(CommandError::BadRequest(
            "redact.findAndMark `query` cannot be empty".to_owned(),
        ));
    }
    let match_case = opt_bool(map, "matchCase")?.unwrap_or(false);
    let whole_word = opt_bool(map, "wholeWord")?.unwrap_or(false);
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;

    let matches = find_all(
        session,
        query,
        &FindOptions {
            match_case,
            whole_word,
            scope: rocx_contracts::FindScope::AllStories,
            ..FindOptions::default()
        },
    )?;
    let mut items = Vec::with_capacity(matches.len());
    for m in matches {
        let start = usize_to_u32(m.start_utf16)?;
        let end = usize_to_u32(m.end_utf16)?;
        if start < end {
            items.push((
                RedactionTarget::ParagraphRange {
                    part_id: m.part_id,
                    paragraph_id: m.paragraph_id,
                    utf16_start: start,
                    utf16_end: end,
                },
                style,
                label.clone(),
            ));
        }
    }
    let added = session.add_redaction_marks_batch(items)?;
    let marks_json: Vec<Value> = added.iter().map(serialize_redaction_mark).collect();
    Ok((
        !added.is_empty(),
        json!({
            "addedCount": added.len(),
            "marks": marks_json,
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

fn exec_redact_list_marks(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let marks: Vec<Value> = session
        .redaction_marks()
        .iter()
        .map(serialize_redaction_mark)
        .collect();
    Ok((false, json!({ "marks": marks, "count": marks.len() })))
}

fn exec_redact_remove_mark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["id"])?;
    let id = opt_u64(map, "id")?
        .ok_or_else(|| CommandError::BadRequest("missing required integer `id`".to_owned()))?;
    if !session.remove_redaction_mark(id) {
        return Err(CommandError::BadRequest(format!(
            "redaction mark `{id}` not found"
        )));
    }
    Ok((
        true,
        json!({ "removed": true, "id": id, "marksCount": session.redaction_marks().len() }),
    ))
}

fn exec_redact_clear_marks(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let cleared = session.clear_redaction_marks();
    Ok((
        cleared > 0,
        json!({ "clearedCount": cleared, "marksCount": 0 }),
    ))
}

#[derive(Default)]
struct RedactPlan {
    para_ranges: BTreeMap<(StoryScope, NodeId), Vec<(usize, usize)>>,
    whole_paragraphs: BTreeSet<(StoryScope, NodeId)>,
    delete_drawings: BTreeMap<(StoryScope, NodeId), bool>,
    delete_blocks: BTreeSet<(StoryScope, NodeId)>,
    skipped_rects: usize,
    unremovable_nodes: Vec<u64>,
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

fn exec_redact_apply_to_document(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["replacement"])?;
    let replacement = opt_str(map, "replacement")?.unwrap_or("[REDACTED]");
    if !is_valid_xml_text(replacement) || replacement.contains('\r') || replacement.len() > 256 {
        return Err(CommandError::BadRequest(
            "redaction replacement must be valid XML 1.0 text <= 256 bytes without CR".to_owned(),
        ));
    }
    if session.redaction_marks().is_empty() {
        return Ok((
            false,
            json!({
                "appliedCount": 0,
                "skippedRects": 0,
                "skippedNodes": 0,
                "unremovableNodes": [],
            }),
        ));
    }

    let plan = build_redact_apply_plan(session)?;
    let applied_ops = apply_redact_plan_atomically(session, &plan, replacement)?;
    if applied_ops > 0 {
        session.normalize_selection_after_mutation();
        if let Some(selected_drawing) = session.selection().selected_drawing() {
            let story = session.selection().story();
            let still_exists = story_part(session.package(), story)
                .is_some_and(|part| find_element_in_part(part, selected_drawing).is_some());
            if !still_exists {
                session.selection_mut_direct().set_selected_drawing(None);
            }
        }
    }
    Ok((
        applied_ops > 0,
        json!({
            "appliedCount": applied_ops,
            "skippedRects": plan.skipped_rects,
            "skippedNodes": plan.unremovable_nodes.len(),
            "unremovableNodes": plan.unremovable_nodes,
        }),
    ))
}

fn build_redact_apply_plan(session: &EditorSession) -> Result<RedactPlan, CommandError> {
    let mut plan = RedactPlan::default();
    let marks = session.redaction_marks().to_vec();
    for mark in marks {
        match mark.target {
            RedactionTarget::PageRect { .. } => {
                plan.skipped_rects += 1;
            }
            RedactionTarget::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            } => {
                let Some(story) = story_scope_for_part_id(session.package(), &part_id) else {
                    plan.unremovable_nodes.push(paragraph_id.0);
                    continue;
                };
                let ranges = session.projected_to_final_ranges(
                    &story,
                    paragraph_id,
                    u32_to_usize(utf16_start),
                    u32_to_usize(utf16_end),
                );
                plan.para_ranges
                    .entry((story, paragraph_id))
                    .or_default()
                    .extend(ranges);
            }
            RedactionTarget::BlockNode { part_id, node_id } => {
                collect_block_redact_target(session, &part_id, node_id, &mut plan);
            }
        }
    }
    Ok(plan)
}

fn collect_block_redact_target(
    session: &EditorSession,
    part_id: &PartId,
    node_id: NodeId,
    plan: &mut RedactPlan,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    let Some(part) = session.package().part(part_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    let Some(elem) = find_element_in_part(part, node_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    match elem.kind {
        NodeKind::Paragraph => {
            plan.whole_paragraphs.insert((story, node_id));
        }
        NodeKind::Table | NodeKind::TableRow => {
            plan.delete_blocks.insert((story, node_id));
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject => {
            let is_media_or_ole = elem.kind == NodeKind::EmbeddedObject
                || read_embedded_object_summary(session.package(), part_id, elem, None).is_some();
            plan.delete_drawings
                .insert((story, node_id), is_media_or_ole);
        }
        _ => {
            plan.unremovable_nodes.push(node_id.0);
        }
    }
}

fn merge_descending_intervals(mut raw: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if raw.is_empty() {
        return raw;
    }
    raw.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(raw.len());
    for (s, e) in raw {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
            continue;
        }
        merged.push((s, e));
    }
    merged.reverse();
    merged
}

fn push_replace_range_ops(
    ops: &mut Vec<TreeDocOp>,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    replacement: &str,
) {
    if end > start {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id,
            start,
            end,
        });
    }
    ops.push(TreeDocOp::InsertText {
        paragraph_id,
        offset: start,
        text: replacement.to_owned(),
    });
}

fn apply_story_redact_plan(
    store: &mut rocx_store::TreePackageStore,
    story: &StoryScope,
    plan: &RedactPlan,
    replacement: &str,
) -> Result<usize, CommandError> {
    let mut applied_count = 0usize;

    let mut range_ops = Vec::new();
    for ((s, paragraph_id), raw_ranges) in &plan.para_ranges {
        if s != story || plan.whole_paragraphs.contains(&(s.clone(), *paragraph_id)) {
            continue;
        }
        for (start, end) in merge_descending_intervals(raw_ranges.clone()) {
            push_replace_range_ops(&mut range_ops, *paragraph_id, start, end, replacement);
            applied_count += 1;
        }
    }
    if !range_ops.is_empty() {
        store.transact_story(story.clone(), range_ops, TransactionOptions::interactive())?;
    }

    let mut drawing_ops = Vec::new();
    for ((s, node_id), &is_media_or_ole) in &plan.delete_drawings {
        if s != story {
            continue;
        }
        let exists = story_part(store.package(), story)
            .is_some_and(|part| find_element_in_part(part, *node_id).is_some());
        if !exists {
            continue;
        }
        let op = if is_media_or_ole {
            TreeDocOp::DeleteEmbeddedObject { node_id: *node_id }
        } else {
            TreeDocOp::DeleteDrawing {
                drawing_id: *node_id,
            }
        };
        drawing_ops.push(op);
        applied_count += 1;
    }
    if !drawing_ops.is_empty() {
        store.transact_story(
            story.clone(),
            drawing_ops,
            TransactionOptions::interactive(),
        )?;
    }

    let mut whole_ops = Vec::new();
    for (s, paragraph_id) in &plan.whole_paragraphs {
        if s != story {
            continue;
        }
        let Some(part) = story_part(store.package(), story) else {
            continue;
        };
        let Some(elem) = find_element_in_part(part, *paragraph_id) else {
            continue;
        };
        let final_len = project_final_paragraph_text(elem).encode_utf16().count();
        push_replace_range_ops(&mut whole_ops, *paragraph_id, 0, final_len, replacement);
        applied_count += 1;
    }
    if !whole_ops.is_empty() {
        store.transact_story(story.clone(), whole_ops, TransactionOptions::interactive())?;
    }

    let mut block_ops = Vec::new();
    for (s, block_id) in &plan.delete_blocks {
        if s != story {
            continue;
        }
        let exists = story_part(store.package(), story)
            .is_some_and(|part| find_element_in_part(part, *block_id).is_some());
        if !exists {
            continue;
        }
        block_ops.push(TreeDocOp::DeleteBlock {
            block_id: *block_id,
        });
        applied_count += 1;
    }
    if !block_ops.is_empty() {
        store.transact_story(story.clone(), block_ops, TransactionOptions::interactive())?;
    }

    Ok(applied_count)
}

fn apply_redact_plan_atomically(
    session: &mut EditorSession,
    plan: &RedactPlan,
    replacement: &str,
) -> Result<usize, CommandError> {
    if plan.is_empty_mutations() {
        return Ok(0);
    }
    let stories = plan.stories();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let mut applied_count = 0usize;
        for story in stories {
            applied_count += apply_story_redact_plan(store, &story, plan, replacement)?;
        }
        Ok((applied_count, None))
    })
}

fn exec_redact_export_flattened_pdf(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["outputPath", "dpi", "style", "stripAllMetadata"])?;
    let raw_out = req_str(map, "outputPath")?;
    let _ = resolve_write_str(session, raw_out)?;

    let dpi_u32 = opt_u32(map, "dpi")?.unwrap_or(u32::from(RedactionPdfOptions::DEFAULT_DPI));
    let dpi = u16::try_from(dpi_u32).map_err(|_| {
        CommandError::Engine(EngineError::InvalidDimension(format!(
            "redaction PDF dpi {dpi_u32} exceeds u16 range"
        )))
    })?;
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let strip_all_metadata = opt_bool(map, "stripAllMetadata")?.unwrap_or(true);
    let opts = RedactionPdfOptions {
        dpi,
        style,
        strip_all_metadata,
    };

    let pdf_bytes = session.build_flattened_redacted_pdf(&opts)?;
    let written_path = super::io_ops::write_document_bytes(
        session.sandbox(),
        Path::new(raw_out.trim()),
        &pdf_bytes,
    )?;
    Ok((
        false,
        json!({
            "path": written_path.to_string_lossy(),
            "bytes": pdf_bytes.len(),
            "dpi": opts.dpi,
            "style": opts.style.as_id_str(),
            "stripAllMetadata": opts.strip_all_metadata,
            "marksApplied": session.redaction_marks().len(),
        }),
    ))
}

pub(super) fn parse_compare_options(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<CompareOptions, CommandError> {
    let author = match opt_str(map, "author")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => session.author().clone(),
    };
    Ok(CompareOptions {
        author,
        date_override: session.date_override().map(str::to_owned),
        compare_formatting: opt_bool(map, "compareFormatting")?.unwrap_or(true),
        compare_tables: opt_bool(map, "compareTables")?.unwrap_or(true),
        compare_headers_footers: opt_bool(map, "compareHeadersFooters")?.unwrap_or(true),
        compare_notes: opt_bool(map, "compareNotes")?.unwrap_or(true),
    })
}

fn import_docx_for_compare(
    session: &EditorSession,
    path: &Path,
    bytes: &[u8],
    limits: rocx_contracts::ResourceLimits,
) -> Result<OoxmlPackage, CommandError> {
    let sandboxed = session.import_via_sandbox_or_custom(
        &FormatId::Docx,
        bytes,
        &ImportOptions {
            limits,
            source_path: Some(path.to_path_buf()),
            ..ImportOptions::default()
        },
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    Ok(sandboxed.import.package)
}

pub(super) fn compare_stats_json(stats: &CompareStats, output_path: Option<&Path>) -> Value {
    let identical = stats.inserted_blocks == 0
        && stats.deleted_blocks == 0
        && stats.modified_paragraphs == 0
        && stats.modified_tables == 0
        && stats.formatting_changes == 0;
    json!({
        "insertedBlocks": stats.inserted_blocks,
        "deletedBlocks": stats.deleted_blocks,
        "modifiedParagraphs": stats.modified_paragraphs,
        "modifiedTables": stats.modified_tables,
        "formattingChanges": stats.formatting_changes,
        "fallbackWholeBlockDiffs": stats.fallback_whole_block_diffs,
        "identical": identical,
        "outputPath": output_path.map(|p| p.to_string_lossy().into_owned()),
    })
}

fn validate_comment_text_param(text: &str) -> Result<(), CommandError> {
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(CommandError::BadRequest(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    if text.len() > MAX_COMMENT_TEXT_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
        )));
    }
    Ok(())
}

fn validate_comment_id_param(value: &str, field: &str) -> Result<(), CommandError> {
    if value.is_empty()
        || value.len() > CommentThreadId::MAX_BYTES
        || !is_xml_safe(value)
        || value.chars().any(char::is_whitespace)
    {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` identifier"
        )));
    }
    Ok(())
}

fn story_scope_for_part_id(pkg: &OoxmlPackage, part_id: &PartId) -> Option<StoryScope> {
    let target_key = part_name_key(part_id.as_str());
    let main_id = pkg.main_part_id();
    if target_key == part_name_key(main_id.as_str()) {
        return Some(StoryScope::Body);
    }
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let Some(target) = rel.resolved_target.as_ref() else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal || part_name_key(target.as_str()) != target_key {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Some(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            REL_TYPE_COMMENTS => {
                return Some(StoryScope::Comments);
            }
            _ => {}
        }
    }
    match target_key.as_str() {
        "word/footnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }),
        "word/endnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }),
        "word/comments.xml" => Some(StoryScope::Comments),
        _ => None,
    }
}

fn move_selection_to_part_paragraph(
    session: &mut EditorSession,
    part_id: &PartId,
    paragraph_id: NodeId,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        return;
    };
    let pos = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id,
        utf16_offset: 0,
    };
    let _ = session.set_selection(DocumentSelection::collapsed(story, pos));
}

fn find_group_paragraph(pkg: &OoxmlPackage, group: &ChangeGroup) -> Option<(PartId, NodeId)> {
    if let Some(found) = group
        .atoms
        .iter()
        .find_map(|a| a.paragraph_id.map(|pid| (a.part_id.clone(), pid)))
    {
        return Some(found);
    }
    let part = pkg.part(&group.primary_part_id)?;
    if let Some(node) = find_element_in_part(part, group.primary_node_id)
        && let Some(pid) = first_paragraph_descendant(node, 0)
    {
        return Some((group.primary_part_id.clone(), pid));
    }
    first_paragraph_descendant(&part.root, 0).map(|pid| (group.primary_part_id.clone(), pid))
}

fn first_paragraph_descendant(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = first_paragraph_descendant(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_comment_anchor_paragraph(
    pkg: &OoxmlPackage,
    comment_id: &str,
    preferred_part: Option<&PartId>,
) -> Option<(PartId, NodeId)> {
    if let Some(pid) = preferred_part
        && let Some(part) = pkg.part(pid)
        && let Some(para_id) = find_comment_anchor_in_part(part, comment_id)
    {
        return Some((pid.clone(), para_id));
    }
    if let Some(para_id) = find_comment_anchor_in_part(pkg.main_part(), comment_id) {
        return Some((pkg.main_part_id().clone(), para_id));
    }
    for (part_id, part) in pkg.parts() {
        if part_id == pkg.main_part_id() || preferred_part == Some(part_id) {
            continue;
        }
        if let Some(para_id) = find_comment_anchor_in_part(part, comment_id) {
            return Some((part_id.clone(), para_id));
        }
    }
    None
}

fn find_comment_anchor_in_part(part: &OoxmlPart, comment_id: &str) -> Option<NodeId> {
    let mut stack = vec![(&part.root, None::<NodeId>, 0usize)];
    while let Some((elem, cur_para, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if matches!(
            elem.kind,
            NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
        ) && elem.wml_attr("id") == Some(comment_id)
            && let Some(pid) = next_para
        {
            return Some(pid);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para, depth + 1));
            }
        }
    }
    None
}

pub(crate) const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

const fn revision_kind_str(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion => "insertion",
        RevisionKind::Deletion => "deletion",
        RevisionKind::MoveFrom => "moveFrom",
        RevisionKind::MoveTo => "moveTo",
        RevisionKind::FormatChange => "formatChange",
        RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
        RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
        RevisionKind::TableRowInsert => "tableRowInsert",
        RevisionKind::TableRowDelete => "tableRowDelete",
        RevisionKind::TableCellMerge => "tableCellMerge",
        RevisionKind::TableCellInsert => "tableCellInsert",
        RevisionKind::TableCellDelete => "tableCellDelete",
        RevisionKind::NumberingChange => "numberingChange",
        RevisionKind::CustomXmlInsert => "customXmlInsert",
        RevisionKind::CustomXmlDelete => "customXmlDelete",
        RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
        RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
    }
}

fn serialize_change_atom(atom: &ChangeAtom) -> Value {
    json!({
        "revisionId": atom.revision_id(),
        "partId": atom.part_id.as_str(),
        "nodeId": atom.node_id.0,
        "paragraphId": atom.paragraph_id.map(|id| id.0),
        "kind": revision_kind_str(atom.kind),
        "author": atom.author(),
        "date": atom.date(),
        "summaryText": atom.summary_text(),
        "locked": atom.locked,
    })
}

fn serialize_change_group(group: &ChangeGroup, author_color: u8, visible: bool) -> Value {
    let summary_text = group.atoms.first().map_or("", ChangeAtom::summary_text);
    let paragraph_id = group
        .atoms
        .iter()
        .find_map(|a| a.paragraph_id.map(|id| id.0));
    let atoms: Vec<Value> = group.atoms.iter().map(serialize_change_atom).collect();
    json!({
        "groupId": group.group_id.0,
        "kind": revision_kind_str(group.primary_kind),
        "author": group.author,
        "date": group.date,
        "primaryPartId": group.primary_part_id.as_str(),
        "primaryNodeId": group.primary_node_id.0,
        "paragraphId": paragraph_id,
        "revisionIds": group.revision_ids,
        "summaryText": summary_text,
        "locked": group.locked,
        "visible": visible,
        "authorColor": author_color,
        "atoms": atoms,
    })
}

fn serialize_comment_entry(entry: &CommentEntry) -> Value {
    json!({
        "id": entry.id,
        "paraId": entry.para_id,
        "author": entry.author,
        "initials": entry.initials,
        "date": entry.date,
        "text": entry.text,
    })
}

fn serialize_comment_thread(thread: &CommentThread) -> Value {
    let replies: Vec<Value> = thread.replies.iter().map(serialize_comment_entry).collect();
    json!({
        "root": serialize_comment_entry(&thread.root),
        "replies": replies,
        "done": thread.done,
        "anchoredPart": thread.anchored_part.as_ref().map(PartId::as_str),
        "anchorPage": thread.anchor_page,
        "anchorYPt": thread.anchor_y_pt,
        "authorColor": thread.author_color.index(),
    })
}

#[cfg(test)]
mod tests;
