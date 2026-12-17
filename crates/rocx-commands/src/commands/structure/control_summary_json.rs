use super::{
    CaretPosition, CommandError, ContentControlKind, ContentControlSummary, ContentControlValue,
    DocumentProtectionEdit, EditorSession, FormValidationRule, LifecycleOp, NodeId, NodeKind,
    NoteKind, OoxmlElement, OoxmlPackage, OoxmlPart, PartId, PartIndex, REL_TYPE_FOOTER,
    REL_TYPE_HEADER, StoreRejection, StoryScope, TransactionOptions, TreeDocOp, Value,
    ancestor_sdt_id, check_paragraphs_unprotected, find_element_in_part, inline_sdt_start_utf16,
    is_node_content_locked, is_paragraph_forms_protected, is_signature_sdt, json,
    list_document_content_controls, localized_reason, obj_or_empty, opt_bool, opt_node_id, opt_str,
    opt_u32, opt_usize, parse_content_control_kind, parse_double_opt_str,
    parse_form_validation_rule_value, parse_opt_sdt_lock, read_document_protection,
    read_image_payload, req_str, story_part, story_part_and_id, u32_to_usize,
};

pub(super) fn exec_insert_footnote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_note(session, params, NoteKind::Footnote)
}

pub(super) fn exec_insert_endnote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_note(session, params, NoteKind::Endnote)
}

pub(super) fn exec_insert_note(
    session: &mut EditorSession,
    params: &Value,
    note_kind: NoteKind,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyNote"),
        )));
    }
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let text = opt_str(map, "text")?.unwrap_or("").to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::InsertNote {
            note_kind,
            paragraph_id,
            offset,
            text,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_insert_content_control(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let inline = opt_bool(map, "inline")?.unwrap_or(true);
    let anchor_id = opt_node_id(map, "anchorId")?.unwrap_or(ordered.start.paragraph_id);
    let range = if inline {
        let s = opt_usize(map, "start")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
        let e = opt_usize(map, "end")?.unwrap_or(
            if ordered.start.paragraph_id == ordered.end.paragraph_id {
                u32_to_usize(ordered.end.utf16_offset)
            } else {
                s
            },
        );
        Some((s, e))
    } else {
        None
    };
    let kind = parse_content_control_kind(map, session.security_providers().signature())?;
    let lock = parse_opt_sdt_lock(opt_str(map, "lock")?)?;
    let alias = opt_str(map, "alias")?.map(ToOwned::to_owned);
    let tag = opt_str(map, "tag")?.map(ToOwned::to_owned);
    let placeholder = opt_str(map, "placeholder")?.map(ToOwned::to_owned);
    let tab_index = opt_u32(map, "tabIndex")?;
    let required = opt_bool(map, "required")?.unwrap_or(false);
    let validation = map
        .get("validation")
        .map(parse_form_validation_rule_value)
        .transpose()?
        .flatten();
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    check_insert_sdt_anchor_unprotected(session, &story, anchor_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertContentControl {
            anchor_id,
            range,
            kind,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            insert_after,
        }],
        TransactionOptions::interactive(),
    )?;
    let sdt_id = story_part(session.package(), &story).and_then(|part| {
        change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("sdt")))
    });
    if let Some(id) = sdt_id {
        session.selection_mut_direct().set_selected_sdt(Some(id));
    }
    Ok((true, json!({ "sdtId": sdt_id.map(|id| id.0) })))
}

pub(super) fn resolve_target_sdt_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "sdtId")?
        .or_else(|| session.selection().selected_sdt())
        .or_else(|| ancestor_sdt_id(session))
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noContentControl",
            )))
        })
}

pub(super) fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_elem_para_ids(ce, out);
        }
    }
}

pub(super) fn resolve_target_node_pids(part: &OoxmlPart, node_id: NodeId) -> Option<Vec<NodeId>> {
    let elem = find_element_in_part(part, node_id)?;
    let mut pids = Vec::new();
    collect_elem_para_ids(elem, &mut pids);
    if pids.is_empty()
        && let Some(enc) = find_enclosing_para_of(&part.root, node_id, None)
    {
        pids.push(enc);
    }
    Some(pids)
}

pub(super) fn check_insert_sdt_anchor_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    anchor_id: NodeId,
) -> Result<(), CommandError> {
    let Some((part_id, part)) = super::super::story_part_and_id(session.package(), story) else {
        return Ok(());
    };
    let Some(pids) = resolve_target_node_pids(part, anchor_id) else {
        return Ok(());
    };
    if pids.is_empty() {
        check_forms_protection_for_pids(session, story, &part_id, &[])?;
        if is_node_content_locked(&part.root, anchor_id, false) {
            return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
        }
        return Ok(());
    }
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &pids)
}

pub(super) fn check_forms_protection_for_pids(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    pids: &[NodeId],
) -> Result<(), CommandError> {
    let prot = read_document_protection(session.package());
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return Ok(());
    }
    let check_idx = |idx: &PartIndex| {
        pids.is_empty()
            || pids
                .iter()
                .any(|&pid| is_paragraph_forms_protected(session.package(), part_id, idx, pid))
    };
    let blocked = if let Some(story_store) = session.store().open_story(story) {
        check_idx(story_store.index())
    } else if let Some(part) = story_part(session.package(), story) {
        check_idx(&PartIndex::build(part))
    } else {
        true
    };
    if blocked {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    Ok(())
}

pub(super) fn check_sdt_forms_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    sdt_id: NodeId,
) -> Result<(), CommandError> {
    let Some((part_id, part)) = super::super::story_part_and_id(session.package(), story) else {
        return Ok(());
    };
    let Some(pids) = resolve_target_node_pids(part, sdt_id) else {
        return Ok(());
    };
    check_forms_protection_for_pids(session, story, &part_id, &pids)
}

pub(super) fn resolve_story_and_part_matching<F>(
    session: &EditorSession,
    node_id: NodeId,
    matches: F,
) -> Option<(StoryScope, PartId, &OoxmlPart, &OoxmlElement)>
where
    F: Fn(&OoxmlPackage, &PartId, &OoxmlElement) -> bool,
{
    let cur = session.selection().story().clone();
    let pkg = session.package();
    if let Some((pid, p)) = story_part_and_id(pkg, &cur)
        && let Some(el) = find_element_in_part(p, node_id)
        && matches(pkg, &pid, el)
    {
        return Some((cur, pid, p, el));
    }
    if let Some((pid, p)) = story_part_and_id(pkg, &StoryScope::Body)
        && let Some(el) = find_element_in_part(p, node_id)
        && matches(pkg, &pid, el)
    {
        return Some((StoryScope::Body, pid, p, el));
    }
    for note_kind in [NoteKind::Footnote, NoteKind::Endnote] {
        let scope = StoryScope::NotesPart { note_kind };
        if let Some((pid, p)) = story_part_and_id(pkg, &scope)
            && let Some(el) = find_element_in_part(p, node_id)
            && matches(pkg, &pid, el)
        {
            return Some((scope, pid, p, el));
        }
    }
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
            let scope = StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            };
            if let Some((pid, p)) = story_part_and_id(pkg, &scope)
                && let Some(el) = find_element_in_part(p, node_id)
                && matches(pkg, &pid, el)
            {
                return Some((scope, pid, p, el));
            }
        }
    }
    None
}

pub(super) fn story_scope_for_part_id(
    pkg: &OoxmlPackage,
    target_part_id: &PartId,
) -> Option<StoryScope> {
    if target_part_id == pkg.main_part_id() {
        return Some(StoryScope::Body);
    }
    for note_kind in [NoteKind::Footnote, NoteKind::Endnote] {
        let scope = StoryScope::NotesPart { note_kind };
        if story_part_and_id(pkg, &scope).is_some_and(|(pid, _)| &pid == target_part_id) {
            return Some(scope);
        }
    }
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
            let scope = StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            };
            if story_part_and_id(pkg, &scope).is_some_and(|(pid, _)| &pid == target_part_id) {
                return Some(scope);
            }
        }
    }
    None
}

pub(super) fn resolve_story_for_sdt(session: &EditorSession, sdt_id: NodeId) -> StoryScope {
    resolve_story_and_part_matching(session, sdt_id, |_, _, el| {
        el.kind == NodeKind::ContentControl
    })
    .map_or_else(
        || session.selection().story().clone(),
        |(story, _, _, _)| story,
    )
}

pub(super) fn parse_picture_sdt_value(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<ContentControlValue, CommandError> {
    let has_image_payload =
        map.contains_key("bytesBase64") || map.contains_key("path") || map.contains_key("bytes");
    if has_image_payload {
        let (image_bytes, inferred_mime) = read_image_payload(session, map)?;
        let content_type = opt_str(map, "contentType")?
            .map(ToOwned::to_owned)
            .or(inferred_mime)
            .ok_or_else(|| {
                CommandError::BadRequest("picture SDT value requires `contentType`".to_owned())
            })?;
        let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
        return Ok(ContentControlValue::Picture {
            image_bytes,
            content_type,
            alt_text,
        });
    }
    let alt_text = parse_double_opt_str(map, "altText")?.ok_or_else(|| {
        CommandError::BadRequest("picture SDT value requires image payload or `altText`".to_owned())
    })?;
    let normalized = alt_text.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    });
    Ok(ContentControlValue::PictureAltText(normalized))
}

pub(super) fn exec_set_content_control_value(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let value = if opt_str(map, "kind")? == Some("picture")
        || map.contains_key("bytesBase64")
        || map.contains_key("path")
        || map.contains_key("bytes")
        || map.contains_key("altText")
    {
        parse_picture_sdt_value(session, map)?
    } else if let Some(checked) = opt_bool(map, "checked")? {
        ContentControlValue::Checkbox(checked)
    } else if map.contains_key("fullDate") || opt_str(map, "kind")? == Some("date") {
        let full_date = opt_str(map, "fullDate")?.map(ToOwned::to_owned);
        let display_text = opt_str(map, "displayText")?
            .or(opt_str(map, "value")?)
            .unwrap_or("")
            .to_owned();
        ContentControlValue::Date {
            full_date,
            display_text,
        }
    } else if opt_str(map, "kind")? == Some("list") {
        ContentControlValue::ListValue(req_str(map, "value")?.to_owned())
    } else {
        ContentControlValue::Text(req_str(map, "value")?.to_owned())
    };
    let story = resolve_story_for_sdt(session, sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlValue { sdt_id, value }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn parse_nullable_u32(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<u32>>, CommandError> {
    if !map.contains_key(key) {
        return Ok(None);
    }
    match opt_u32(map, key)? {
        Some(v) => Ok(Some(Some(v))),
        None => Ok(Some(None)),
    }
}

pub(super) fn parse_nullable_validation(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<FormValidationRule>>, CommandError> {
    let Some(raw) = map.get("validation") else {
        return Ok(None);
    };
    Ok(Some(parse_form_validation_rule_value(raw)?))
}

pub(super) fn exec_form_set_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let alias = parse_double_opt_str(map, "alias")?;
    let tag = parse_double_opt_str(map, "tag")?;
    let lock = parse_opt_sdt_lock(opt_str(map, "lock")?)?;
    let placeholder = parse_double_opt_str(map, "placeholder")?;
    let tab_index = parse_nullable_u32(map, "tabIndex")?;
    let required = opt_bool(map, "required")?;
    let validation = parse_nullable_validation(map)?;
    let kind = if map.get("kind").is_some_and(|v| !v.is_null()) {
        Some(parse_content_control_kind(
            map,
            session.security_providers().signature(),
        )?)
    } else {
        None
    };

    let story = resolve_story_for_sdt(session, sdt_id);
    check_sdt_forms_unprotected(session, &story, sdt_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlProperties {
            sdt_id,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            kind,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": sdt_id.0 })))
}

pub(super) fn exec_form_remove_control(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let keep_content = opt_bool(map, "keepContent")?.unwrap_or(false);
    let story = resolve_story_for_sdt(session, sdt_id);
    check_sdt_forms_unprotected(session, &story, sdt_id)?;
    session.transact_story(
        story,
        [TreeDocOp::RemoveContentControl {
            sdt_id,
            keep_content,
        }],
        TransactionOptions::interactive(),
    )?;
    if session.selection().selected_sdt() == Some(sdt_id) {
        session.selection_mut_direct().set_selected_sdt(None);
    }
    session.normalize_selection_after_mutation();
    Ok((true, json!({ "sdtId": sdt_id.0 })))
}

pub(super) fn exec_form_toggle_checkbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let explicit = opt_bool(map, "checked")?;
    let controls = list_document_content_controls(session.package());
    let summary = controls.iter().find(|c| c.sdt_id == sdt_id);
    let current_checked = match summary {
        Some(c) => match c.kind {
            ContentControlKind::Checkbox { checked } => checked,
            _ => {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "form.toggleCheckbox target must be a checkbox content control".to_owned(),
                )));
            }
        },
        None => {
            for part in session.package().parts().values() {
                if let Some(el) = find_element_in_part(part, sdt_id)
                    && is_signature_sdt(el)
                {
                    rocx_store::authorize_signature_sdt_provider(Some(
                        session.security_providers().signature(),
                    ))
                    .map_err(CommandError::Rejected)?;
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "form.toggleCheckbox target must be a checkbox content control".to_owned(),
                    )));
                }
            }
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        }
    };
    let next_checked = explicit.unwrap_or(!current_checked);
    let story = resolve_story_for_sdt(session, sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::Checkbox(next_checked),
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": sdt_id.0, "checked": next_checked })))
}

pub(super) fn control_summary_to_json(c: &ContentControlSummary) -> Value {
    let mut gallery: Option<&str> = None;
    let mut category: Option<&str> = None;
    let mut unique: Option<bool> = None;
    let mut section_title: Option<&str> = None;
    let mut allow_insert_delete: Option<bool> = None;
    let (kind_str, checked, combo_box, items, format, locale) = match &c.kind {
        ContentControlKind::PlainText => ("plainText", None, None, None, None, None),
        ContentControlKind::RichText => ("richText", None, None, None, None, None),
        ContentControlKind::Picture => ("picture", None, None, None, None, None),
        ContentControlKind::SignatureLine => ("signatureLine", None, None, None, None, None),
        ContentControlKind::Checkbox { checked } => {
            ("checkbox", Some(*checked), None, None, None, None)
        }
        ContentControlKind::Dropdown { items, combo_box } => (
            if *combo_box { "comboBox" } else { "dropdown" },
            None,
            Some(*combo_box),
            Some(
                items
                    .iter()
                    .map(|it| json!({ "displayText": it.display_text, "value": it.value }))
                    .collect::<Vec<_>>(),
            ),
            None,
            None,
        ),
        ContentControlKind::Date { format, locale } => (
            "date",
            None,
            None,
            None,
            format.as_deref(),
            locale.as_deref(),
        ),
        ContentControlKind::Group => ("group", None, None, None, None, None),
        ContentControlKind::Equation => ("equation", None, None, None, None, None),
        ContentControlKind::Citation => ("citation", None, None, None, None, None),
        ContentControlKind::Bibliography => ("bibliography", None, None, None, None, None),
        ContentControlKind::DocPartObj {
            gallery: g,
            category: cat,
            unique: u,
        } => {
            gallery = g.as_deref();
            category = cat.as_deref();
            unique = Some(*u);
            ("docPartObj", None, None, None, None, None)
        }
        ContentControlKind::DocPartList {
            gallery: g,
            category: cat,
            unique: u,
        } => {
            gallery = g.as_deref();
            category = cat.as_deref();
            unique = Some(*u);
            ("docPartList", None, None, None, None, None)
        }
        ContentControlKind::RepeatingSection {
            section_title: st,
            allow_insert_delete: aid,
        } => {
            section_title = st.as_deref();
            allow_insert_delete = Some(*aid);
            ("repeatingSection", None, None, None, None, None)
        }
        ContentControlKind::RepeatingSectionItem => {
            ("repeatingSectionItem", None, None, None, None, None)
        }
    };
    json!({
        "sdtId": c.sdt_id.0,
        "partId": c.part_id.as_str(),
        "kind": kind_str,
        "alias": c.alias,
        "tag": c.tag,
        "lock": c.lock,
        "placeholder": c.placeholder,
        "showingPlaceholder": c.showing_placeholder,
        "tabIndex": c.tab_index,
        "required": c.required,
        "validation": c.validation,
        "value": c.current_value,
        "fullDate": c.full_date,
        "pictureAlt": c.picture_alt,
        "validationError": c.validation_error,
        "inTableCell": c.in_table_cell,
        "documentOrder": c.document_order,
        "checked": checked,
        "comboBox": combo_box,
        "items": items,
        "format": format,
        "locale": locale,
        "gallery": gallery,
        "category": category,
        "unique": unique,
        "sectionTitle": section_title,
        "allowInsertDelete": allow_insert_delete,
    })
}

pub(super) fn exec_form_list_controls(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let controls: Vec<Value> = list_document_content_controls(session.package())
        .iter()
        .map(control_summary_to_json)
        .collect();
    Ok((false, json!({ "controls": controls })))
}

pub(super) fn exec_form_validate_all(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let controls = list_document_content_controls(session.package());
    let errors: Vec<Value> = controls
        .iter()
        .filter_map(|c| {
            c.validation_error.as_deref().map(|msg| {
                json!({
                    "sdtId": c.sdt_id.0,
                    "alias": c.alias,
                    "tag": c.tag,
                    "message": msg,
                })
            })
        })
        .collect();
    Ok((
        false,
        json!({
            "valid": errors.is_empty(),
            "errorCount": errors.len(),
            "totalControls": controls.len(),
            "errors": errors,
        }),
    ))
}

pub(super) fn find_first_para_in_elem(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_first_para_in_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_enclosing_para_of(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.kind == NodeKind::Paragraph {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_enclosing_para_of(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn exec_form_next_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    navigate_form_field(session, params, true)
}

pub(super) fn exec_form_prev_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    navigate_form_field(session, params, false)
}

pub(super) fn navigate_form_field(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let controls = list_document_content_controls(session.package());
    if controls.is_empty() {
        return Ok((false, json!({ "sdtId": Value::Null })));
    }
    let anchor = opt_node_id(map, "fromSdtId")?
        .or_else(|| session.selection().selected_sdt())
        .or_else(|| ancestor_sdt_id(session));
    let target_idx = match anchor.and_then(|id| controls.iter().position(|c| c.sdt_id == id)) {
        Some(pos) if forward => (pos + 1) % controls.len(),
        Some(pos) => (pos + controls.len() - 1) % controls.len(),
        None if forward => 0,
        None => controls.len() - 1,
    };
    let target = &controls[target_idx];
    let target_story = resolve_story_for_sdt(session, target.sdt_id);
    if let Some((part_id, part)) = super::super::story_part_and_id(session.package(), &target_story)
    {
        let para_id = find_element_in_part(part, target.sdt_id)
            .and_then(find_first_para_in_elem)
            .or_else(|| find_enclosing_para_of(&part.root, target.sdt_id, None));
        if let Some(pid) = para_id {
            let start_u16 = find_element_in_part(part, pid)
                .and_then(|p| inline_sdt_start_utf16(p, target.sdt_id))
                .and_then(|off| u32::try_from(off).ok())
                .unwrap_or(0);
            session.selection_mut_direct().set_story_and_collapse(
                target_story,
                CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: start_u16,
                },
            );
        }
    }
    session
        .selection_mut_direct()
        .set_selected_sdt(Some(target.sdt_id));
    Ok((
        false,
        json!({
            "sdtId": target.sdt_id.0,
            "alias": target.alias,
            "tag": target.tag,
            "tabIndex": target.tab_index,
        }),
    ))
}

pub(super) fn exec_form_design_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let next = opt_bool(map, "enabled")?.unwrap_or(!session.form_design_mode());
    session.set_form_design_mode(next);
    Ok((false, json!({ "designMode": next })))
}
