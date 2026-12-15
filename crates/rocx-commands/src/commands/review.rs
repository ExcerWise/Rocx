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
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::{
        AuthorIdentity, CommandId, ControlErrorCode, MarkupFilter, MarkupViewMode, NodeId,
        ResourceLimits, RevisionChangeId,
    };
    use rocx_layout::CaretPosition;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS, ops::find_element_in_part,
        project_final_paragraph_text, serialize_ooxml_part, write_zip_deterministic,
    };
    use serde_json::{Value, json};

    use crate::commands::{CommandOutcome, CommandRequest};
    use crate::error::CommandError;
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    fn cmd(id: &str) -> CommandId {
        CommandId::new(id).expect("valid CommandId")
    }

    fn exec(
        session: &mut EditorSession,
        id: &str,
        params: Value,
    ) -> Result<CommandOutcome, CommandError> {
        session.execute_command(CommandRequest::new(cmd(id), params))
    }

    fn build_pkg(body_xml: &str, settings_xml: &str) -> OoxmlPackage {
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
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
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
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("parse pkg")
            .0
    }

    #[test]
    fn review_commands_navigate_accept_reject_and_respect_protection_and_filters() {
        let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">Hello </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
            <w:p><w:del w:id="6" w:author="Alice" w:date="2026-11-22T10:05:00Z"><w:r><w:delText>obsolete</w:delText></w:r></w:del></w:p>
        "#;
        let mut session = EditorSession::from_package(
            build_pkg(body, ""),
            None,
            SessionConfig {
                author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
                date_override: Some("2026-11-22T12:00:00Z".to_owned()),
                ..SessionConfig::default()
            },
        )
        .expect("session");
        let paras = session.store().body().index().paragraphs().to_vec();

        assert_review_toggles_and_modes(&mut session);
        let (g0, g1) = assert_review_list_and_navigation(&mut session, &paras);
        assert_review_filter_refusals(&mut session, g1);
        assert_review_accept_reject_and_undo(&mut session, &paras, g0, g1);
        assert_review_tracked_changes_protection();
    }

    fn assert_review_toggles_and_modes(session: &mut EditorSession) {
        assert!(!session.snapshot().track_revisions);
        let tc1 = exec(session, "review.toggleTrackChanges", json!({})).expect("toggle on");
        assert!(tc1.changed);
        assert!(session.snapshot().track_revisions);
        let tc2 = exec(
            session,
            "review.toggleTrackChanges",
            json!({ "enabled": false }),
        )
        .expect("toggle off");
        assert!(tc2.changed);
        assert!(!session.snapshot().track_revisions);

        exec(
            session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("set allMarkup");
        assert_eq!(session.markup_mode(), MarkupViewMode::AllMarkup);
        assert!(
            exec(
                session,
                "review.setMarkupMode",
                json!({ "mode": "invalidMode" })
            )
            .is_err()
        );

        let pane_on = exec(session, "review.toggleReviewingPane", json!({})).expect("pane on");
        assert!(pane_on.snapshot.reviewing_pane_open);
        let pane_off = exec(
            session,
            "review.toggleReviewingPane",
            json!({ "open": false }),
        )
        .expect("pane off");
        assert!(!pane_off.snapshot.reviewing_pane_open);
    }

    fn assert_review_list_and_navigation(
        session: &mut EditorSession,
        paras: &[NodeId],
    ) -> (u64, u64) {
        let list = exec(session, "review.listChanges", json!({})).expect("listChanges");
        let changes = list.data["changes"].as_array().expect("changes array");
        assert_eq!(changes.len(), 3);
        assert_eq!(list.data["reviewers"], json!(["Alice", "Bob"]));
        assert!(list.data["authorColors"]["Alice"].is_number());
        assert!(list.data["authorColors"]["Bob"].is_number());
        let g0 = changes[0]["groupId"].as_u64().expect("g0");
        let g1 = changes[1]["groupId"].as_u64().expect("g1");

        let n1 = exec(session, "review.nextChange", json!({})).expect("next 1");
        assert_eq!(n1.snapshot.active_change_id.map(|id| id.0), Some(g0));
        assert_eq!(n1.snapshot.selection.focus().paragraph_id, paras[0]);

        let n2 = exec(session, "review.nextChange", json!({})).expect("next 2");
        assert_eq!(n2.snapshot.active_change_id.map(|id| id.0), Some(g1));
        assert_eq!(n2.snapshot.selection.focus().paragraph_id, paras[1]);

        let p_back = exec(session, "review.prevChange", json!({})).expect("prev");
        assert_eq!(p_back.snapshot.active_change_id.map(|id| id.0), Some(g0));
        assert_eq!(p_back.snapshot.selection.focus().paragraph_id, paras[0]);
        (g0, g1)
    }

    fn assert_review_filter_refusals(session: &mut EditorSession, g1: u64) {
        exec(
            session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": ["Bob"] }),
        )
        .expect("hide Bob");
        assert_eq!(
            session.markup_filter(),
            &MarkupFilter {
                hidden_authors: BTreeSet::from(["Bob".to_owned()]),
                ..MarkupFilter::default()
            }
        );
        let inc_single = exec(session, "review.acceptChange", json!({ "groupId": g1 }))
            .expect_err("incomplete group must refuse");
        assert_eq!(
            inc_single.disabled_reason_key(),
            Some("review.refusedIncompleteGroup")
        );
        let inc_all = exec(session, "review.acceptAll", json!({}))
            .expect_err("acceptAll with partial group must refuse");
        assert_eq!(
            inc_all.disabled_reason_key(),
            Some("review.refusedIncompleteGroup")
        );
        exec(
            session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": [] }),
        )
        .expect("clear filter");
    }

    fn assert_review_accept_reject_and_undo(
        session: &mut EditorSession,
        paras: &[NodeId],
        _g0: u64,
        g1: u64,
    ) {
        let acc_next = exec(session, "review.acceptAndNext", json!({})).expect("acceptAndNext");
        assert!(acc_next.changed);
        assert_eq!(acc_next.snapshot.active_change_id.map(|id| id.0), Some(g1));
        assert_eq!(acc_next.snapshot.selection.focus().paragraph_id, paras[1]);
        let p0_elem = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
        assert_eq!(project_final_paragraph_text(p0_elem), "Hello world");
        assert!(
            !String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap()
                .contains("<w:ins")
        );

        let rej_all = exec(session, "review.rejectAll", json!({})).expect("rejectAll");
        assert!(rej_all.changed);
        assert_eq!(rej_all.snapshot.active_change_id, None);
        let list_empty = exec(session, "review.listChanges", json!({})).expect("list after");
        assert_eq!(list_empty.data["changes"].as_array().unwrap().len(), 0);
        assert!(session.undo().is_some());
        let list_restored =
            exec(session, "review.listChanges", json!({})).expect("list after undo");
        assert_eq!(list_restored.data["changes"].as_array().unwrap().len(), 2);
    }

    fn assert_review_tracked_changes_protection() {
        let mut tc_prot = EditorSession::from_package(
            build_pkg(
                r#"<w:p><w:ins w:id="1" w:author="Alice"><w:r><w:t>Locked</w:t></w:r></w:ins></w:p>"#,
                r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            ),
            None,
            SessionConfig::default(),
        )
        .expect("tc session");
        assert_eq!(
            tc_prot
                .can_execute(&cmd("review.toggleTrackChanges"))
                .reason_key,
            Some("disabledReason.trackedOnly")
        );
        assert_eq!(
            tc_prot.can_execute(&cmd("review.acceptAll")).reason_key,
            Some("disabledReason.trackedOnly")
        );
        let err_disable = exec(
            &mut tc_prot,
            "review.toggleTrackChanges",
            json!({ "enabled": false }),
        )
        .expect_err("cannot disable tracking under TrackedChanges protection");
        assert_eq!(
            err_disable.disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
        let err_accept = exec(&mut tc_prot, "review.acceptAll", json!({}))
            .expect_err("cannot acceptAll under TrackedChanges protection");
        assert_eq!(err_accept.control_error_code(), ControlErrorCode::Rejected);
        assert_eq!(
            err_accept.disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
    }

    #[test]
    fn comment_commands_crud_navigate_and_honor_comments_protection() {
        let pkg = build_pkg(
            "<w:p><w:r><w:t>Alpha beta</w:t></w:r></w:p><w:p><w:r><w:t>Gamma delta</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
        );
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
                date_override: Some("2026-11-22T12:00:00Z".to_owned()),
                markup_mode: MarkupViewMode::AllMarkup,
                ..SessionConfig::default()
            },
        )
        .expect("comments-protected session");

        assert_eq!(
            session.can_execute(&cmd("edit.insertText")).reason_key,
            Some("disabledReason.viewing")
        );
        assert!(session.can_execute(&cmd("comment.create")).enabled);

        let paras = session.store().body().index().paragraphs().to_vec();
        let (c1_id, c2_id) = seed_two_comments_and_reply(&mut session, &paras);
        assert_comment_edit_resolve_and_reopen(&mut session, &c1_id);
        assert_comment_navigation_and_delete(&mut session, &paras, &c1_id, &c2_id);
        assert_comment_readonly_and_forms_protection();
    }

    fn seed_two_comments_and_reply(
        session: &mut EditorSession,
        paras: &[NodeId],
    ) -> (String, String) {
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let c1_out = exec(session, "comment.create", json!({ "text": "Root 1" }))
            .expect("create c1 under Comments protection");
        let c1_id = c1_out.data["commentId"].as_str().unwrap().to_owned();

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let c2_out = exec(session, "comment.create", json!({ "text": "Root 2" })).expect("c2");
        let c2_id = c2_out.data["commentId"].as_str().unwrap().to_owned();

        let r_out = exec(
            session,
            "comment.reply",
            json!({ "parentCommentId": c1_id, "text": "Reply 1" }),
        )
        .expect("reply");
        assert!(r_out.changed);
        (c1_id, c2_id)
    }

    fn assert_comment_edit_resolve_and_reopen(session: &mut EditorSession, c1_id: &str) {
        exec(
            session,
            "comment.edit",
            json!({ "commentId": c1_id, "text": "Edited root 1" }),
        )
        .expect("edit");
        exec(session, "comment.resolve", json!({ "commentId": c1_id })).expect("resolve");
        let listed_resolved = exec(session, "comment.listThreads", json!({})).expect("listThreads");
        let threads_res = listed_resolved.data["threads"].as_array().unwrap();
        assert_eq!(threads_res.len(), 2);
        assert_eq!(threads_res[0]["root"]["text"], "Edited root 1");
        assert_eq!(threads_res[0]["replies"].as_array().unwrap().len(), 1);
        assert_eq!(threads_res[0]["done"], true);
        assert_eq!(threads_res[0]["anchorPage"], 0);
        assert!(threads_res[0]["anchorYPt"].is_number());
        assert_eq!(threads_res[1]["anchorPage"], 0);
        assert!(threads_res[1]["anchorYPt"].is_number());

        exec(session, "comment.reopen", json!({ "commentId": c1_id })).expect("reopen");
        let pane = exec(session, "comment.togglePane", json!({})).expect("toggle pane");
        assert!(pane.snapshot.comments_pane_open);
    }

    fn assert_comment_navigation_and_delete(
        session: &mut EditorSession,
        paras: &[NodeId],
        c1_id: &str,
        c2_id: &str,
    ) {
        let nav_1 = exec(session, "comment.next", json!({})).expect("next 1");
        assert_eq!(nav_1.snapshot.active_comment_id.as_deref(), Some(c2_id));
        assert_eq!(nav_1.snapshot.selection.focus().paragraph_id, paras[1]);

        let nav_2 = exec(session, "comment.next", json!({})).expect("next 2");
        assert_eq!(nav_2.snapshot.active_comment_id.as_deref(), Some(c1_id));
        assert_eq!(nav_2.snapshot.selection.focus().paragraph_id, paras[0]);

        let nav_prev = exec(session, "comment.prev", json!({})).expect("prev");
        assert_eq!(nav_prev.snapshot.active_comment_id.as_deref(), Some(c2_id));
        assert_eq!(nav_prev.snapshot.selection.focus().paragraph_id, paras[1]);

        let nav_prev_back = exec(session, "comment.prev", json!({})).expect("prev back");
        assert_eq!(
            nav_prev_back.snapshot.active_comment_id.as_deref(),
            Some(c1_id)
        );
        assert_eq!(
            nav_prev_back.snapshot.selection.focus().paragraph_id,
            paras[0]
        );

        let del = exec(session, "comment.delete", json!({ "commentId": c1_id })).expect("delete");
        assert!(del.changed);
        assert_eq!(del.snapshot.active_comment_id, None);
        let after_del = exec(session, "comment.listThreads", json!({})).expect("list after");
        assert_eq!(after_del.data["threads"].as_array().unwrap().len(), 1);
    }

    fn assert_comment_readonly_and_forms_protection() {
        let ro_pkg = build_pkg(
            "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
        );
        let mut ro_session =
            EditorSession::from_package(ro_pkg, None, SessionConfig::default()).expect("ro");
        assert_eq!(
            ro_session.can_execute(&cmd("comment.create")).reason_key,
            Some("disabledReason.viewing")
        );
        let err_ro = exec(
            &mut ro_session,
            "comment.create",
            json!({ "text": "Blocked" }),
        )
        .expect_err("ReadOnly must block comment.create");
        assert_eq!(err_ro.disabled_reason_key(), Some("disabledReason.viewing"));
        assert_eq!(
            ro_session.can_execute(&cmd("comment.next")).reason_key,
            Some("disabledReason.noComments")
        );

        let forms_pkg = build_pkg(
            r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>LockedSec</w:t></w:r></w:p>
               <w:p><w:r><w:t>OpenSec</w:t></w:r></w:p>
               <w:sectPr><w:formProt w:val="0"/></w:sectPr>"#,
            r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#,
        );
        let mut forms_session =
            EditorSession::from_package(forms_pkg, None, SessionConfig::default()).expect("forms");
        let forms_paras = forms_session.store().body().index().paragraphs().to_vec();
        let forms_part = forms_session.package().main_part_id().clone();
        assert_eq!(
            forms_session.can_execute(&cmd("comment.create")).reason_key,
            Some("disabledReason.viewing")
        );
        forms_session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: forms_part,
                    paragraph_id: forms_paras[1],
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(forms_session.can_execute(&cmd("comment.create")).enabled);
    }

    fn collect_comment_span_text(para: &rocx_store::OoxmlElement, comment_id: &str) -> String {
        fn walk(
            elem: &rocx_store::OoxmlElement,
            comment_id: &str,
            inside: &mut bool,
            out: &mut String,
        ) {
            if elem.kind == rocx_store::NodeKind::CommentRangeStart
                && elem.wml_attr("id") == Some(comment_id)
            {
                *inside = true;
                return;
            }
            if elem.kind == rocx_store::NodeKind::CommentRangeEnd
                && elem.wml_attr("id") == Some(comment_id)
            {
                *inside = false;
                return;
            }
            for child in &elem.children {
                if let Some(text) = child.as_text() {
                    if *inside {
                        out.push_str(&text.value);
                    }
                } else if let Some(ce) = child.as_element() {
                    walk(ce, comment_id, inside, out);
                }
            }
        }
        let mut inside = false;
        let mut out = String::new();
        walk(para, comment_id, &mut inside, &mut out);
        out
    }

    #[test]
    fn comment_create_excludes_hidden_insertions_in_original_and_all_markup_modes() {
        let pkg = build_pkg(
            r#"<w:p><w:r><w:t xml:space="preserve">Hello </w:t></w:r><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins><w:r><w:t>world</w:t></w:r></w:p>
               <w:p><w:r><w:t>Next para</w:t></w:r></w:p>"#,
            "",
        );
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
                date_override: Some("2026-11-22T12:00:00Z".to_owned()),
                markup_mode: MarkupViewMode::Original,
                ..SessionConfig::default()
            },
        )
        .expect("session");
        let part_id = session.package().main_part_id().clone();
        let paras = session.store().body().index().paragraphs().to_vec();

        // In Original mode, projected paragraph text is "Hello world"; selecting "world" [6, 11)
        // must anchor over "world" [12, 17) rather than [6, 17) (which includes <w:ins>"added "</w:ins>).
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 6,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 11,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let c_orig = exec(
            &mut session,
            "comment.create",
            json!({ "text": "Orig span" }),
        )
        .expect("create in Original mode");
        let c_orig_id = c_orig.data["commentId"].as_str().unwrap().to_owned();
        let p0_orig = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
        assert_eq!(collect_comment_span_text(p0_orig, &c_orig_id), "world");

        // Cross-paragraph selection starting at "world" in Original mode must also skip hidden <w:ins>.
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 6,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[1],
                        utf16_offset: 4,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let c_cross = exec(
            &mut session,
            "comment.create",
            json!({ "text": "Cross span" }),
        )
        .expect("create cross-paragraph in Original mode");
        let c_cross_id = c_cross.data["commentId"].as_str().unwrap().to_owned();
        let p0_cross = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
        assert_eq!(collect_comment_span_text(p0_cross, &c_cross_id), "world");

        // In AllMarkup mode, "world" is at [12, 17) and also anchors exclusively over "world".
        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("switch to AllMarkup");
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 12,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: paras[0],
                        utf16_offset: 17,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let c_all = exec(
            &mut session,
            "comment.create",
            json!({ "text": "All span" }),
        )
        .expect("create in AllMarkup mode");
        let c_all_id = c_all.data["commentId"].as_str().unwrap().to_owned();
        let p0_all = find_element_in_part(session.package().main_part(), paras[0]).unwrap();
        assert_eq!(collect_comment_span_text(p0_all, &c_all_id), "world");
    }

    #[test]
    fn review_filter_hiding_active_change_clears_and_resolves_next_visible() {
        let body = r#"
            <w:p><w:ins w:id="1" w:author="Alice" w:date="2026-11-22T10:00:00Z"><w:r><w:t>First</w:t></w:r></w:ins></w:p>
            <w:p><w:ins w:id="2" w:author="Bob" w:date="2026-11-22T10:05:00Z"><w:r><w:t>Second</w:t></w:r></w:ins></w:p>
        "#;
        let mut session =
            EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
                .expect("session");

        let list = exec(&mut session, "review.listChanges", json!({})).expect("list");
        let g_alice = RevisionChangeId(list.data["changes"][0]["groupId"].as_u64().unwrap());
        let g_bob = RevisionChangeId(list.data["changes"][1]["groupId"].as_u64().unwrap());

        let n1 = exec(&mut session, "review.nextChange", json!({})).expect("nextChange");
        assert_eq!(n1.snapshot.active_change_id, Some(g_alice));

        let filtered = exec(
            &mut session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": ["Alice"] }),
        )
        .expect("hide Alice");
        assert!(filtered.changed);
        assert_eq!(filtered.snapshot.active_change_id, None);
        assert!(session.can_execute(&cmd("review.acceptAndNext")).enabled);

        let accepted = exec(&mut session, "review.acceptAndNext", json!({}))
            .expect("acceptAndNext skips hidden Alice and resolves Bob");
        assert!(accepted.changed);
        let remaining = exec(&mut session, "review.listChanges", json!({})).expect("list after");
        let rem_arr = remaining.data["changes"].as_array().unwrap();
        assert_eq!(rem_arr.len(), 1);
        assert_eq!(rem_arr[0]["author"], "Alice");

        // Defense in depth: even if active_change_id points to a hidden group, acceptChange skips to visible group.
        let mut s2 =
            EditorSession::from_package(build_pkg(body, ""), None, SessionConfig::default())
                .expect("s2");
        s2.set_markup_filter(MarkupFilter {
            hidden_authors: BTreeSet::from(["Alice".to_owned()]),
            ..MarkupFilter::default()
        });
        s2.set_active_change_id(Some(g_alice));
        let acc2 = exec(&mut s2, "review.acceptChange", json!({}))
            .expect("acceptChange skips hidden active group and resolves Bob");
        assert!(acc2.changed);
        assert_ne!(g_alice, g_bob);
        let rem2 = exec(&mut s2, "review.listChanges", json!({})).expect("list s2");
        assert_eq!(rem2.data["changes"][0]["author"], "Alice");
    }

    #[test]
    fn comment_resolve_reopen_and_delete_require_comment_id() {
        let mut session = EditorSession::from_package(
            build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
            None,
            SessionConfig {
                author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
                date_override: Some("2026-11-22T12:00:00Z".to_owned()),
                ..SessionConfig::default()
            },
        )
        .expect("session");

        let created = exec(&mut session, "comment.create", json!({ "text": "Keep me" }))
            .expect("create comment");
        assert!(session.active_comment_id().is_some());
        assert_eq!(created.data["commentId"], "1");

        for (id, payload) in [
            ("comment.resolve", json!({})),
            ("comment.resolve", json!({ "commentId": null })),
            ("comment.reopen", json!({})),
            ("comment.reopen", json!({ "commentId": null })),
            ("comment.delete", json!({})),
            ("comment.delete", json!({ "commentId": null })),
        ] {
            let err = exec(&mut session, id, payload)
                .expect_err("missing/null required commentId must fail");
            assert!(
                matches!(err, CommandError::BadRequest(_)),
                "{id} returned {err:?}"
            );
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }

        let threads = exec(&mut session, "comment.listThreads", json!({})).expect("list");
        assert_eq!(threads.data["threads"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn set_document_protection_applies_and_removes_editing_restrictions() {
        use rocx_store::{DocumentProtectionEdit, StoreRejection, read_document_protection};

        let mut session = EditorSession::from_package(
            build_pkg("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", ""),
            None,
            SessionConfig::default(),
        )
        .expect("session");

        let prot_res = exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforcement": true }),
        )
        .expect("apply readOnly protection");
        assert!(prot_res.changed);
        assert!(
            session
                .can_execute(&cmd("review.setDocumentProtection"))
                .enabled
        );
        assert!(
            session
                .can_execute(&cmd("review.setDocumentProtection"))
                .active
        );
        assert_eq!(
            read_document_protection(session.package()).edit,
            DocumentProtectionEdit::ReadOnly
        );
        assert!(read_document_protection(session.package()).enforced);

        let blocked = exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Blocked" }),
        )
        .expect_err("readOnly must block insertText");
        assert!(matches!(
            blocked,
            CommandError::Rejected(StoreRejection::DocumentProtected)
        ));

        let unprot_res = exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "none", "enforcement": false }),
        )
        .expect("remove protection under readOnly");
        assert!(unprot_res.changed);
        assert!(
            !session
                .can_execute(&cmd("review.setDocumentProtection"))
                .active
        );

        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Unlocked " }),
        )
        .expect("insertText succeeds after protection removed");

        // Undo insertText, then undo protection removal -> ReadOnly is active again.
        exec(&mut session, "edit.undo", json!({})).expect("undo insertText");
        exec(&mut session, "edit.undo", json!({})).expect("undo protection removal");
        assert_eq!(
            read_document_protection(session.package()).edit,
            DocumentProtectionEdit::ReadOnly
        );
        assert!(read_document_protection(session.package()).enforced);
        assert!(exec(&mut session, "edit.insertText", json!({ "text": "Nope" })).is_err());

        // Redo protection removal -> unprotected and editable again.
        assert!(session.redo().is_some());
        assert_eq!(
            read_document_protection(session.package()).edit,
            DocumentProtectionEdit::None
        );
        exec(&mut session, "edit.insertText", json!({ "text": "Again" }))
            .expect("insertText succeeds after redo");

        // All other ST_DocProtect modes apply cleanly and remain switchable even while protected.
        for (wire, expected) in [
            ("Comments", DocumentProtectionEdit::Comments),
            ("trackedChanges", DocumentProtectionEdit::TrackedChanges),
            ("Forms", DocumentProtectionEdit::Forms),
        ] {
            exec(
                &mut session,
                "review.setDocumentProtection",
                json!({ "edit": wire, "enforced": true, "formattingRestrictions": true }),
            )
            .expect("switch protection mode");
            let prot = read_document_protection(session.package());
            assert_eq!(prot.edit, expected);
            assert!(prot.enforced);
        }

        // Reject invalid payloads cleanly.
        for bad in [
            json!({ "edit": "bogus" }),
            json!({ "edit": "none", "enforcement": true }),
            json!({ "edit": "readOnly", "enforcement": true, "enforced": false }),
            json!({ "edit": "readOnly", "unknownField": 1 }),
        ] {
            assert!(matches!(
                exec(&mut session, "review.setDocumentProtection", bad).unwrap_err(),
                CommandError::BadRequest(_)
            ));
        }
    }

    struct M20TempDir(std::path::PathBuf);

    impl M20TempDir {
        fn new(prefix: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rocx_m20_review_{prefix}_{}_{}",
                std::process::id(),
                id
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create M20 temp dir");
            Self(dir)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for M20TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn collect_text_chars(elem: &rocx_store::OoxmlElement) -> usize {
        let mut total = 0usize;
        for child in &elem.children {
            match child {
                rocx_store::OoxmlNode::Text(t) => {
                    total += t.value.chars().filter(|c| !c.is_whitespace()).count();
                }
                rocx_store::OoxmlNode::Element(ce) => {
                    total += collect_text_chars(ce);
                }
            }
        }
        total
    }

    fn write_docx(path: &std::path::Path, pkg: &OoxmlPackage) {
        let bytes = pkg.to_bytes().expect("serialize docx");
        std::fs::write(path, bytes).expect("write docx");
    }

    fn assert_privacy_scrub_and_undo_round_trip() {
        let body = r#"<w:p w:rsidR="00AA11BB"><w:r><w:t>Confidential body</w:t></w:r></w:p>"#;
        let pkg = build_pkg(body, "");
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default())
            .expect("session from pkg");

        exec(
            &mut session,
            "doc.setProperties",
            json!({ "creator": "SecretAuthor", "lastModifiedBy": "SecretEditor" }),
        )
        .expect("set core props");
        exec(
            &mut session,
            "comment.create",
            json!({ "text": "Internal review comment" }),
        )
        .expect("create comment");

        let audit_before = exec(&mut session, "privacy.auditMetadata", json!({}))
            .expect("privacy.auditMetadata before scrub");
        assert_eq!(audit_before.data["hasFindings"], json!(true));
        assert_eq!(audit_before.data["author"], json!("SecretAuthor"));
        assert_eq!(audit_before.data["commentCount"], json!(1));
        assert!(
            audit_before.data["rsidCount"].as_u64().unwrap_or(0) >= 1,
            "expected rsidCount >= 1"
        );

        let scrub = exec(
            &mut session,
            "privacy.stripMetadata",
            json!({
                "stripCoreProperties": true,
                "stripAppProperties": true,
                "stripCustomProperties": true,
                "stripComments": true,
                "acceptAndStripRevisions": true,
                "stripRsids": true,
                "stripPrinterAndAuthorSettings": true,
                "stripImageMetadata": true
            }),
        )
        .expect("privacy.stripMetadata");
        assert!(scrub.changed);
        assert!(scrub.data["clearedCoreFields"].as_u64().unwrap_or(0) >= 2);
        assert_eq!(scrub.data["removedComments"], json!(1));
        assert!(scrub.data["strippedRsids"].as_u64().unwrap_or(0) >= 1);

        let audit_after = exec(&mut session, "privacy.auditMetadata", json!({}))
            .expect("privacy.auditMetadata after scrub");
        assert_eq!(audit_after.data["hasFindings"], json!(false));
        assert_eq!(audit_after.data["commentCount"], json!(0));
        assert_eq!(audit_after.data["rsidCount"], json!(0));

        assert!(session.undo().is_some(), "undo must revert privacy scrub");
        let audit_undone = exec(&mut session, "privacy.auditMetadata", json!({}))
            .expect("privacy.auditMetadata after undo");
        assert_eq!(audit_undone.data["hasFindings"], json!(true));
        assert_eq!(audit_undone.data["author"], json!("SecretAuthor"));
        assert_eq!(audit_undone.data["commentCount"], json!(1));
    }

    fn assert_redaction_and_flattened_pdf_round_trip(write_dir: &std::path::Path) {
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.to_path_buf()]),
            ..SessionConfig::default()
        })
        .expect("blank session");
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Account SSN 123-45-6789 stays secret." }),
        )
        .expect("insert secret text");
        let para_id = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        let sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: para_id,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset: 7,
            },
        )
        .expect("selection");
        session.set_selection(sel).expect("set selection");

        let add_sel = exec(
            &mut session,
            "redact.addSelection",
            json!({ "style": "black", "label": "PII" }),
        )
        .expect("redact.addSelection");
        assert!(add_sel.changed);
        let found = exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "123-45-6789", "matchCase": true, "wholeWord": false, "style": "black" }),
        )
        .expect("redact.findAndMark");
        assert_eq!(found.data["addedCount"], json!(1));
        assert_eq!(session.redaction_marks().len(), 2);

        let listed = exec(&mut session, "redact.listMarks", json!({})).expect("redact.listMarks");
        assert_eq!(listed.data["count"], json!(2));

        let pdf_path = write_dir.join("redacted.pdf");
        let exported = exec(
            &mut session,
            "redact.exportFlattenedPdf",
            json!({
                "outputPath": pdf_path.to_string_lossy(),
                "dpi": 150,
                "style": "black",
                "stripAllMetadata": true
            }),
        )
        .expect("redact.exportFlattenedPdf");
        assert!(exported.data["bytes"].as_u64().unwrap_or(0) > 0);

        let pdf_bytes = std::fs::read(&pdf_path).expect("read redacted pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        for forbidden in [
            b"/StructTreeRoot".as_slice(),
            b"/Outlines".as_slice(),
            b"/Annots".as_slice(),
            b"/Font".as_slice(),
            b"/Info".as_slice(),
            b"/Metadata".as_slice(),
            b"123-45-6789".as_slice(),
        ] {
            assert!(
                !contains_subslice(&pdf_bytes, forbidden),
                "redacted flattened PDF leaked {:?}",
                String::from_utf8_lossy(forbidden)
            );
        }
        let imported = rocx_io::DocumentImporter::import(
            &rocx_io::PdfImporter,
            &pdf_bytes,
            &rocx_io::ImportOptions::default(),
        )
        .expect("PdfImporter parses flattened PDF");
        assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

        let applied = exec(&mut session, "redact.applyToDocument", json!({}))
            .expect("redact.applyToDocument");
        assert!(applied.changed);
        let p_after = find_element_in_part(session.package().main_part(), para_id).expect("para");
        let text_after = project_final_paragraph_text(p_after);
        assert!(text_after.contains("[REDACTED]"));
        assert!(!text_after.contains("123-45-6789"));
        assert!(session.undo().is_some(), "undo must restore redacted text");
        let p_undone = find_element_in_part(session.package().main_part(), para_id).expect("para");
        assert!(project_final_paragraph_text(p_undone).contains("123-45-6789"));

        let cleared = exec(&mut session, "redact.clearMarks", json!({})).expect("clearMarks");
        assert!(cleared.changed);
        assert!(session.redaction_marks().is_empty());
    }

    fn assert_merge3way_and_codecs_round_trip(
        read_dir: &std::path::Path,
        write_dir: &std::path::Path,
    ) {
        let base_pkg = build_pkg("<w:p><w:r><w:t>Alpha</w:t></w:r></w:p>", "");
        let ours_pkg = build_pkg(
            "<w:p><w:r><w:t>Alpha</w:t></w:r></w:p><w:p><w:r><w:t>Ours addition</w:t></w:r></w:p>",
            "",
        );
        let theirs_pkg = build_pkg(
            "<w:p><w:r><w:t>Alpha</w:t></w:r></w:p><w:p><w:r><w:t>Theirs addition</w:t></w:r></w:p>",
            "",
        );
        let base_path = read_dir.join("base.docx");
        let ours_path = read_dir.join("ours.docx");
        let theirs_path = read_dir.join("theirs.docx");
        let merged_path = write_dir.join("merged.docx");
        write_docx(&base_path, &base_pkg);
        write_docx(&ours_path, &ours_pkg);
        write_docx(&theirs_path, &theirs_pkg);

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: crate::PathSandbox::confined(
                vec![read_dir.to_path_buf(), write_dir.to_path_buf()],
                vec![write_dir.to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .expect("sandboxed session");
        let merged = exec(
            &mut session,
            "compare.merge3Way",
            json!({
                "basePath": base_path.to_string_lossy(),
                "oursPath": ours_path.to_string_lossy(),
                "theirsPath": theirs_path.to_string_lossy(),
                "outputPath": merged_path.to_string_lossy(),
                "conflictPolicy": "keepBothAsTracked",
                "oursAuthor": "Alice",
                "theirsAuthor": "Bob"
            }),
        )
        .expect("compare.merge3Way");
        assert!(merged.data["oursInsertedBlocks"].as_u64().unwrap_or(0) >= 1);
        assert!(merged.data["theirsInsertedBlocks"].as_u64().unwrap_or(0) >= 1);
        assert!(merged_path.exists());

        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Codec export sample" }),
        )
        .expect("insert codec text");
        for (ext, fmt) in [
            ("rtf", "rtf"),
            ("txt", "txt"),
            ("html", "html"),
            ("epub", "epub"),
        ] {
            let loss = exec(
                &mut session,
                "file.inspectExportLoss",
                json!({ "format": fmt }),
            )
            .expect("file.inspectExportLoss");
            assert_eq!(loss.data["format"], json!(fmt));
            let out = write_dir.join(format!("doc.{ext}"));
            let exp = exec(
                &mut session,
                "file.export",
                json!({ "path": out.to_string_lossy(), "format": fmt }),
            )
            .expect("file.export");
            assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
            assert!(out.exists());
        }
    }

    #[test]
    fn m20_privacy_redaction_merge_and_codec_commands_round_trip() {
        let dir = M20TempDir::new("all");
        let read_dir = dir.path().join("read");
        let write_dir = dir.path().join("write");
        std::fs::create_dir_all(&read_dir).expect("create read_dir");
        std::fs::create_dir_all(&write_dir).expect("create write_dir");

        assert_privacy_scrub_and_undo_round_trip();
        assert_redaction_and_flattened_pdf_round_trip(&write_dir);
        assert_merge3way_and_codecs_round_trip(&read_dir, &write_dir);
    }

    #[test]
    fn m20_edge_cases_redaction_limits_apply_and_merge_policies() {
        let dir = M20TempDir::new("edge");
        let allowed_dir = dir.path().join("allowed");
        let outside_dir = dir.path().join("outside");
        std::fs::create_dir_all(&allowed_dir).expect("create allowed");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let pkg = build_pkg(
            "<w:p><w:r><w:t>Keep first para</w:t></w:r></w:p><w:p><w:r><w:t>Drop second block</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>SecretCell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>",
            "",
        );
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                sandbox: crate::PathSandbox::confined(
                    vec![allowed_dir.clone()],
                    vec![allowed_dir.clone()],
                ),
                ..SessionConfig::default()
            },
        )
        .expect("session");

        let paras = session.store().body().index().paragraphs().to_vec();
        let tables = session.store().body().index().tables().to_vec();
        let part_id = session.package().main_part_id().clone();
        assert!(paras.len() >= 2);
        assert_eq!(tables.len(), 1);

        let r1 = exec(
            &mut session,
            "redact.addRect",
            json!({
                "pageIndex": 0,
                "xPt": 72.0,
                "yPt": 72.0,
                "widthPt": 100.0,
                "heightPt": 24.0,
                "style": "white",
                "label": "Logo"
            }),
        )
        .expect("redact.addRect");
        let id1 = r1.data["mark"]["id"].as_u64().expect("id1");
        let removed = exec(&mut session, "redact.removeMark", json!({ "id": id1 }))
            .expect("redact.removeMark");
        assert_eq!(removed.data["removed"], json!(true));
        let missing_err = exec(&mut session, "redact.removeMark", json!({ "id": id1 }))
            .expect_err("missing mark id");
        assert_eq!(
            missing_err.control_error_code(),
            rocx_contracts::ControlErrorCode::BadRequest
        );

        let r2 = exec(
            &mut session,
            "redact.addRect",
            json!({ "pageIndex": 0, "xPt": 72.0, "yPt": 100.0, "widthPt": 80.0, "heightPt": 16.0, "style": "white" }),
        )
        .expect("second rect");
        let id2 = r2.data["mark"]["id"].as_u64().expect("id2");
        assert!(id2 > id1, "redaction mark IDs must remain monotonic");

        session
            .add_redaction_mark(
                rocx_contracts::RedactionTarget::BlockNode {
                    part_id: part_id.clone(),
                    node_id: paras[1],
                },
                rocx_contracts::RedactionStyle::Black,
                Some("WholePara".to_owned()),
            )
            .expect("add Paragraph BlockNode mark");
        session
            .add_redaction_mark(
                rocx_contracts::RedactionTarget::BlockNode {
                    part_id,
                    node_id: tables[0],
                },
                rocx_contracts::RedactionStyle::Black,
                Some("WholeTable".to_owned()),
            )
            .expect("add Table BlockNode mark");

        let bad_dpi_low = session
            .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
                dpi: 71,
                style: rocx_contracts::RedactionStyle::White,
                strip_all_metadata: true,
            })
            .expect_err("dpi 71 must fail");
        assert_eq!(
            bad_dpi_low.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
        let bad_dpi_high = session
            .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
                dpi: 301,
                style: rocx_contracts::RedactionStyle::Black,
                strip_all_metadata: true,
            })
            .expect_err("dpi 301 must fail");
        assert_eq!(
            bad_dpi_high.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );

        let pdf_min_dpi = session
            .build_flattened_redacted_pdf(&rocx_contracts::RedactionPdfOptions {
                dpi: 72,
                style: rocx_contracts::RedactionStyle::White,
                strip_all_metadata: true,
            })
            .expect("dpi 72 flattened pdf");
        assert!(pdf_min_dpi.starts_with(b"%PDF-1."));

        let applied = exec(&mut session, "redact.applyToDocument", json!({}))
            .expect("apply blocks + page rect");
        assert_eq!(applied.data["appliedCount"], json!(2));
        assert_eq!(applied.data["skippedRects"], json!(1));
        let p_after = find_element_in_part(session.package().main_part(), paras[1])
            .expect("redacted para remains");
        assert_eq!(project_final_paragraph_text(p_after), "[REDACTED]");
        assert!(
            find_element_in_part(session.package().main_part(), tables[0]).is_none(),
            "Table BlockNode redaction mark must delete table"
        );

        let escape_pdf = outside_dir.join("escape.pdf");
        let sandbox_err = exec(
            &mut session,
            "redact.exportFlattenedPdf",
            json!({ "outputPath": escape_pdf.to_string_lossy() }),
        )
        .expect_err("sandbox must reject escape PDF path");
        assert_eq!(
            sandbox_err.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );

        exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
        let batch: Vec<_> = (0..=crate::MAX_REDACTION_MARKS)
            .map(|i| {
                (
                    rocx_contracts::RedactionTarget::PageRect {
                        page_index: 0,
                        x_pt: 1.0 + i as f64,
                        y_pt: 1.0,
                        width_pt: 2.0,
                        height_pt: 2.0,
                    },
                    rocx_contracts::RedactionStyle::Black,
                    None,
                )
            })
            .collect();
        assert!(session.add_redaction_marks_batch(batch).is_err());

        let base_p = allowed_dir.join("base.docx");
        let ours_p = allowed_dir.join("ours.docx");
        let theirs_p = allowed_dir.join("theirs.docx");
        let esc_in = outside_dir.join("esc.docx");
        let esc_out = outside_dir.join("merged.docx");
        write_docx(
            &base_p,
            &build_pkg("<w:p><w:r><w:t>Base</w:t></w:r></w:p>", ""),
        );
        write_docx(
            &ours_p,
            &build_pkg("<w:p><w:r><w:t>Ours</w:t></w:r></w:p>", ""),
        );
        write_docx(
            &theirs_p,
            &build_pkg("<w:p><w:r><w:t>Theirs</w:t></w:r></w:p>", ""),
        );
        write_docx(
            &esc_in,
            &build_pkg("<w:p><w:r><w:t>Esc</w:t></w:r></w:p>", ""),
        );

        for policy in ["preferOurs", "preferTheirs"] {
            let res = exec(
                &mut session,
                "compare.merge3Way",
                json!({
                    "basePath": base_p.to_string_lossy(),
                    "oursPath": ours_p.to_string_lossy(),
                    "theirsPath": theirs_p.to_string_lossy(),
                    "conflictPolicy": policy,
                    "returnBase64": true,
                    "activatePreview": true
                }),
            )
            .expect("merge policy");
            assert!(res.changed);
            assert_eq!(res.data["conflictPolicy"], json!(policy));
            assert!(!res.data["docxBase64"].as_str().unwrap_or("").is_empty());
        }

        let err_in = exec(
            &mut session,
            "compare.merge3Way",
            json!({
                "basePath": esc_in.to_string_lossy(),
                "oursPath": ours_p.to_string_lossy(),
                "theirsPath": theirs_p.to_string_lossy(),
            }),
        )
        .expect_err("escape input rejected");
        assert_eq!(
            err_in.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );

        let err_out = exec(
            &mut session,
            "compare.merge3Way",
            json!({
                "basePath": base_p.to_string_lossy(),
                "oursPath": ours_p.to_string_lossy(),
                "theirsPath": theirs_p.to_string_lossy(),
                "outputPath": esc_out.to_string_lossy(),
            }),
        )
        .expect_err("escape output rejected");
        assert_eq!(
            err_out.control_error_code(),
            rocx_contracts::ControlErrorCode::Rejected
        );
    }

    #[test]
    fn m20_redaction_paragraph_range_remaps_across_markup_mode_and_filter_changes() {
        let dir = M20TempDir::new("remap_markup");
        let write_dir = dir.path().join("write");
        std::fs::create_dir_all(&write_dir).expect("create write_dir");

        let pkg = build_pkg(
            r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">REMOVED_TEXT </w:delText></w:r></w:del><w:r><w:t xml:space="preserve">SSN 123-45-6789 end</w:t></w:r></w:p><w:p><w:del w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">OLD </w:delText></w:r></w:del><w:r><w:t>TAIL_SECRET</w:t></w:r></w:p><w:p><w:ins w:id="3" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">ADDED_ONLY </w:t></w:r></w:ins><w:r><w:t>KeepLive</w:t></w:r></w:p>"#,
            "",
        );
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
                ..SessionConfig::default()
            },
        )
        .expect("session");
        let paras = session.store().body().index().paragraphs().to_vec();
        assert_eq!(paras.len(), 3);

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("set allMarkup");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "123-45-6789", "matchCase": true }),
        )
        .expect("mark 123-45-6789");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "REMOVED_TEXT", "matchCase": true }),
        )
        .expect("mark deleted span");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "TAIL_SECRET", "matchCase": true }),
        )
        .expect("mark tail after del");

        assert_eq!(session.redaction_marks().len(), 3);
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_start: 24,
                utf16_end: 35,
            }
        );

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "noMarkup" }),
        )
        .expect("switch to noMarkup");

        assert_eq!(
            session.redaction_marks().len(),
            2,
            "deleted-only span must drop when switching to noMarkup"
        );
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_start: 11,
                utf16_end: 22,
            }
        );
        assert_eq!(
            session.redaction_marks()[1].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_start: 0,
                utf16_end: 11,
            }
        );

        let pdf_path = write_dir.join("nomarkup_redacted.pdf");
        exec(
            &mut session,
            "redact.exportFlattenedPdf",
            json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
        )
        .expect("export flattened PDF in noMarkup");
        let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(!contains_subslice(&pdf_bytes, b"123-45-6789"));
        assert!(!contains_subslice(&pdf_bytes, b"TAIL_SECRET"));
        let imported = rocx_io::DocumentImporter::import(
            &rocx_io::PdfImporter,
            &pdf_bytes,
            &rocx_io::ImportOptions::default(),
        )
        .expect("PdfImporter parses flattened PDF");
        assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

        let boundary_mark_id = session.redaction_marks()[1].id;
        exec(
            &mut session,
            "redact.removeMark",
            json!({ "id": boundary_mark_id }),
        )
        .expect("remove mark sitting directly on <w:del> boundary before untracked store edit");

        let applied = exec(&mut session, "redact.applyToDocument", json!({}))
            .expect("apply remapped redaction in noMarkup");
        assert_eq!(applied.data["appliedCount"], json!(1));
        let p0 = find_element_in_part(session.package().main_part(), paras[0]).expect("p0");
        assert_eq!(
            project_final_paragraph_text(p0),
            "Prefix SSN [REDACTED] end"
        );

        assert!(session.undo().is_some(), "undo redaction");
        exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("back to allMarkup");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "123-45-6789", "matchCase": true }),
        )
        .expect("mark 123-45-6789 again");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "TAIL_SECRET", "matchCase": true }),
        )
        .expect("mark TAIL_SECRET again");

        exec(
            &mut session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": ["Bob"] }),
        )
        .expect("hide Bob");
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_start: 11,
                utf16_end: 22,
            }
        );
        assert_eq!(
            session.redaction_marks()[1].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_start: 0,
                utf16_end: 11,
            }
        );

        exec(
            &mut session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": [] }),
        )
        .expect("restore Bob");
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_start: 24,
                utf16_end: 35,
            }
        );
        assert_eq!(
            session.redaction_marks()[1].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_start: 4,
                utf16_end: 15,
            }
        );

        exec(&mut session, "redact.clearMarks", json!({})).expect("clear marks");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "ADDED_ONLY", "matchCase": true }),
        )
        .expect("mark ins-only span");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "KeepLive", "matchCase": true }),
        )
        .expect("mark live span after ins");
        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "original" }),
        )
        .expect("switch to original");
        assert_eq!(
            session.redaction_marks().len(),
            1,
            "insertion-only span must drop in Original mode"
        );
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::ParagraphRange {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[2],
                utf16_start: 0,
                utf16_end: 8,
            }
        );
    }

    #[test]
    fn m20_redact_apply_to_document_removes_selected_drawing_and_supports_undo_redo() {
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        let change = session
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 0,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: TINY_PNG.to_vec(),
                    name: "ConfidentialPic".to_owned(),
                    alt_text: None,
                    anchor: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .expect("insert drawing");
        let drawing_id = *change
            .created_nodes
            .iter()
            .find(|&&id| {
                find_element_in_part(session.package().main_part(), id)
                    .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
            })
            .expect("created drawing");
        assert_eq!(session.store().body().index().drawings(), &[drawing_id]);

        let mut sel = DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
        );
        sel.set_selected_drawing(Some(drawing_id));
        session.set_selection(sel).expect("select drawing");

        let marked = exec(
            &mut session,
            "redact.addSelection",
            json!({ "style": "black", "label": "SecretPic" }),
        )
        .expect("redact.addSelection drawing");
        assert!(marked.changed);
        assert_eq!(session.redaction_marks().len(), 1);
        assert_eq!(
            session.redaction_marks()[0].target,
            rocx_contracts::RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: drawing_id,
            }
        );

        let applied = exec(&mut session, "redact.applyToDocument", json!({}))
            .expect("redact.applyToDocument");
        assert!(applied.changed, "drawing redaction must modify document");
        assert_eq!(applied.data["appliedCount"], json!(1));
        assert_eq!(applied.data["skippedNodes"], json!(0));
        assert!(
            find_element_in_part(session.package().main_part(), drawing_id).is_none(),
            "drawing node must be removed from main part"
        );
        assert!(
            session.store().body().index().drawings().is_empty(),
            "drawing index must be updated"
        );
        assert!(
            session.selection().selected_drawing().is_none(),
            "selected_drawing must clear after removal"
        );
        rocx_store::validate_package_invariants(session.package())
            .expect("package invariants remain valid after drawing redaction");

        // Applying again with the stale drawing mark reports it instead of silently succeeding.
        let second = exec(&mut session, "redact.applyToDocument", json!({}))
            .expect("re-apply with stale drawing mark");
        assert!(!second.changed);
        assert_eq!(second.data["appliedCount"], json!(0));
        assert_eq!(second.data["skippedNodes"], json!(1));
        assert_eq!(second.data["unremovableNodes"], json!([drawing_id.0]));

        assert!(session.undo().is_some(), "undo must restore drawing");
        assert!(
            find_element_in_part(session.package().main_part(), drawing_id).is_some(),
            "drawing must be restored on undo"
        );
        rocx_store::validate_package_invariants(session.package())
            .expect("package invariants valid after undo");

        assert!(session.redo().is_some(), "redo must remove drawing again");
        assert!(
            find_element_in_part(session.package().main_part(), drawing_id).is_none(),
            "drawing must be removed again on redo"
        );
        rocx_store::validate_package_invariants(session.package())
            .expect("package invariants valid after redo");
    }

    #[test]
    fn m20_redaction_preserves_deleted_and_inserted_marks_across_view_transitions_and_pdf_export() {
        let dir = M20TempDir::new("preserve_marks");
        let write_dir = dir.path().join("write");
        std::fs::create_dir_all(&write_dir).expect("create write_dir");

        let pkg = build_pkg(
            r#"<w:p><w:r><w:t xml:space="preserve">Prefix </w:t></w:r><w:del w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:delText xml:space="preserve">DELETED_SECRET </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve">INSERTED_SECRET </w:t></w:r></w:ins><w:r><w:t>Live</w:t></w:r></w:p>"#,
            "",
        );
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                sandbox: crate::PathSandbox::confined(Vec::new(), vec![write_dir.clone()]),
                ..SessionConfig::default()
            },
        )
        .expect("session");

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("set allMarkup");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "DELETED_SECRET", "matchCase": true }),
        )
        .expect("mark deleted secret");
        exec(
            &mut session,
            "redact.findAndMark",
            json!({ "query": "INSERTED_SECRET", "matchCase": true }),
        )
        .expect("mark inserted secret");

        assert_eq!(session.redaction_marks().len(), 2);
        let del_mark = session.redaction_marks()[0].clone();
        let ins_mark = session.redaction_marks()[1].clone();

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "noMarkup" }),
        )
        .expect("switch to noMarkup");
        assert_eq!(session.redaction_marks().len(), 1);

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "original" }),
        )
        .expect("switch to original");
        assert!(session.redaction_marks().is_empty());

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("switch back to allMarkup");
        assert_eq!(session.redaction_marks().len(), 2);
        assert_eq!(session.redaction_marks()[0], del_mark);
        assert_eq!(session.redaction_marks()[1], ins_mark);

        exec(
            &mut session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": ["Bob"] }),
        )
        .expect("hide Bob");
        assert_eq!(session.redaction_marks().len(), 1);
        exec(
            &mut session,
            "review.setMarkupFilter",
            json!({ "hiddenAuthors": [] }),
        )
        .expect("restore Bob");
        assert_eq!(session.redaction_marks().len(), 2);
        assert_eq!(session.redaction_marks()[0], del_mark);
        assert_eq!(session.redaction_marks()[1], ins_mark);

        let pdf_path = write_dir.join("restored_allmarkup_redacted.pdf");
        exec(
            &mut session,
            "redact.exportFlattenedPdf",
            json!({ "outputPath": pdf_path.to_string_lossy(), "dpi": 100 }),
        )
        .expect("export flattened pdf");
        let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-1."));
        assert!(!contains_subslice(&pdf_bytes, b"DELETED_SECRET"));
        assert!(!contains_subslice(&pdf_bytes, b"INSERTED_SECRET"));
        let imported = rocx_io::DocumentImporter::import(
            &rocx_io::PdfImporter,
            &pdf_bytes,
            &rocx_io::ImportOptions::default(),
        )
        .expect("parse flattened pdf");
        assert_eq!(collect_text_chars(&imported.package.main_part().root), 0);

        // Removing a suspended mark by ID or clearing all marks keeps hidden marks from resurrecting.
        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "noMarkup" }),
        )
        .expect("switch to noMarkup");
        let rm = exec(
            &mut session,
            "redact.removeMark",
            json!({ "id": del_mark.id }),
        )
        .expect("remove suspended mark by id");
        assert_eq!(rm.data["removed"], json!(true));
        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "allMarkup" }),
        )
        .expect("back to allMarkup after removeMark");
        assert_eq!(session.redaction_marks(), &[ins_mark]);
    }

    #[test]
    fn comment_create_switches_no_markup_to_simple_markup_preserving_explicit_modes() {
        let pkg = build_pkg(r#"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>"#, "");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        assert_eq!(session.markup_mode(), MarkupViewMode::NoMarkup);

        exec(
            &mut session,
            "comment.create",
            json!({ "text": "Show comments" }),
        )
        .expect("create comment in NoMarkup");
        assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);

        for explicit in [MarkupViewMode::AllMarkup, MarkupViewMode::Original] {
            session.set_markup_mode(explicit);
            exec(
                &mut session,
                "comment.create",
                json!({ "text": "Explicit mode" }),
            )
            .expect("create comment in explicit mode");
            assert_eq!(session.markup_mode(), explicit);
        }
    }
}
