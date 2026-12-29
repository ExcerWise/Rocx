use super::{
    AuthorIdentity, BTreeMap, BTreeSet, CanExecuteState, ChangeGroup, CommandError,
    DocumentProtectionEdit, EditorSession, EngineError, MAX_SCAN_DEPTH, Map, MarkupFilter,
    MarkupViewMode, NodeId, NodeKind, OoxmlElement, OoxmlPackage, RegisteredCommand,
    RevisionInventory, StoryScope, TrackedAuthoringEngine, Value, can_apply_redaction,
    can_redact_selection, can_strip_privacy, enabled_state, exec_accept_all, exec_accept_and_next,
    exec_accept_change, exec_comment_create, exec_comment_delete, exec_comment_edit,
    exec_comment_list_threads, exec_comment_next, exec_comment_prev, exec_comment_reopen,
    exec_comment_reply, exec_comment_resolve, exec_comment_toggle_pane, exec_list_changes,
    exec_next_change, exec_prev_change, exec_privacy_audit_metadata, exec_privacy_strip_metadata,
    exec_redact_add_rect, exec_redact_add_selection, exec_redact_apply_to_document,
    exec_redact_clear_marks, exec_redact_export_flattened_pdf, exec_redact_find_and_mark,
    exec_redact_list_marks, exec_redact_remove_mark, exec_reject_all, exec_reject_and_next,
    exec_reject_change, exec_toggle_reviewing_pane, json, localized_disabled, markup_mode_str,
    obj_or_empty, opt_bool, read_document_protection, read_tracking_settings, register_cmd,
    reject_unknown_keys, req_str,
};

pub(super) fn register_review_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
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

pub(super) fn register_comment_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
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

pub(super) fn register_privacy_and_redaction_commands(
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
    register_cmd(
        entries,
        "redact.togglePane",
        false,
        false,
        can_redaction_pane,
        exec_redact_toggle_pane,
    );
}

pub(super) fn can_redaction_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.redaction_pane_open())
}

pub(super) fn exec_redact_toggle_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.redaction_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_redaction_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

pub(super) fn can_always(_session: &EditorSession) -> CanExecuteState {
    enabled_state(false)
}

pub(super) fn can_reviewing_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.reviewing_pane_open())
}

pub(super) fn can_comments_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.comments_pane_open())
}

pub(super) fn can_set_document_protection(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    enabled_state(prot.enforced && prot.edit != DocumentProtectionEdit::None)
}

pub(super) fn parse_protection_edit(raw: &str) -> Result<DocumentProtectionEdit, CommandError> {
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

pub(super) fn exec_set_document_protection(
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

pub(super) fn can_toggle_track_changes(session: &EditorSession) -> CanExecuteState {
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

pub(super) fn can_navigate_changes(session: &EditorSession) -> CanExecuteState {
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

pub(super) fn can_resolve_changes(session: &EditorSession) -> CanExecuteState {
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

pub(super) fn can_comment_create(session: &EditorSession) -> CanExecuteState {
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

pub(super) fn body_paragraph_disables_forms_protection(
    pkg: &OoxmlPackage,
    paragraph_id: NodeId,
) -> bool {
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

pub(super) fn scan_section_after_anchor<'a>(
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

pub(super) fn can_comment_mutate_existing(session: &EditorSession) -> CanExecuteState {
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

pub(super) fn can_navigate_comments(session: &EditorSession) -> CanExecuteState {
    if !session.cached_has_comments() {
        return localized_disabled(session, "disabledReason.noComments");
    }
    enabled_state(false)
}

pub(super) fn exec_toggle_track_changes(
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

pub(super) fn exec_set_markup_mode(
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

pub(super) fn exec_set_markup_filter(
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

pub(super) fn parse_opt_hidden_authors(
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
