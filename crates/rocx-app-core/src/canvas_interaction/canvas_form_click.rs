use super::{
    CanvasFormClickOutcome, CaretPosition, CommandError, CommandId, CommandRequest,
    ContentControlLock, DocumentProtectionEdit, DocumentSelection, EditorSession,
    InlineFormPickerKind, InlineFormPickerState, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, SdtControlBox, SystemTime, UNIX_EPOCH, active_sdt_for_session,
    find_element_in_part, hit_test_sdt_control_at_page_point, is_canvas_read_only,
    is_legacy_form_control_kind, json, list_document_content_controls, part_id_to_story_scope,
    read_document_protection, read_tracking_settings,
};

pub(super) fn find_part_for_node(package: &OoxmlPackage, target_id: NodeId) -> Option<PartId> {
    for (part_id, part) in package.parts() {
        if !part_id.as_str().ends_with(".rels") && find_element_in_part(part, target_id).is_some() {
            return Some(part_id.clone());
        }
    }
    None
}

pub(super) fn has_locked_sdt_ancestor(
    elem: &OoxmlElement,
    target: NodeId,
    ancestor_locked: bool,
) -> bool {
    let next_locked = ancestor_locked || elem_is_locked_sdt(elem);
    if elem.id == target {
        return next_locked;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && find_element_in_part_subtree(ce, target)
        {
            return has_locked_sdt_ancestor(ce, target, next_locked);
        }
    }
    false
}

pub(super) fn find_element_in_part_subtree(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| find_element_in_part_subtree(ce, target))
}

pub(super) fn elem_is_locked_sdt(elem: &OoxmlElement) -> bool {
    if !(elem.kind == NodeKind::ContentControl || elem.is_wml("sdt")) {
        return false;
    }
    let Some(pr) = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lock"))
        .and_then(|l| l.wml_attr("val"))
        .is_some_and(|v| matches!(v, "contentLocked" | "sdtContentLocked"))
}

pub(super) fn sdt_interaction_block_reason(
    session: &EditorSession,
    part_id: &PartId,
    ctl: &SdtControlBox,
) -> Option<&'static str> {
    if is_canvas_read_only(session) {
        return Some("disabledReason.viewing");
    }
    let prot = read_document_protection(session.package());
    if prot.enforced
        && !matches!(
            prot.edit,
            DocumentProtectionEdit::None | DocumentProtectionEdit::Forms
        )
    {
        return Some("disabledReason.viewing");
    }
    if read_tracking_settings(session.package()).track_revisions {
        return Some("disabledReason.trackedOnly");
    }
    if matches!(
        ctl.lock,
        ContentControlLock::ContentLocked | ContentControlLock::SdtContentLocked
    ) {
        return Some("disabledReason.contentLocked");
    }
    if let Some(part) = session.package().part(part_id) {
        if has_locked_sdt_ancestor(&part.root, ctl.node_id, false) {
            return Some("disabledReason.contentLocked");
        }
        if ctl.control_kind.as_ref() == "legacyCheckBox"
            && legacy_form_field_disabled(part, ctl.node_id)
        {
            return Some("disabledReason.unavailable");
        }
    }
    None
}

pub(super) fn legacy_form_field_disabled(part: &OoxmlPart, fld_char_id: NodeId) -> bool {
    let Some(fc) = find_element_in_part(part, fld_char_id) else {
        return false;
    };
    let Some(ff_data) = fc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ffData"))
    else {
        return false;
    };
    ff_data
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("enabled"))
        .and_then(|e| e.wml_attr("val"))
        .is_some_and(|v| matches!(v, "0" | "false" | "off"))
}

pub(super) fn focus_session_on_sdt_control(
    session: &mut EditorSession,
    part_id: &PartId,
    ctl: &SdtControlBox,
) {
    let mut next_sel = if let Some(scope) = part_id_to_story_scope(session.package(), part_id)
        && let Some(part) = session.package().part(part_id)
        && let Some(pid) = find_first_or_enclosing_para(part, ctl.node_id)
    {
        let off = ctl.utf16_range.map_or(0, |(s, _)| s);
        DocumentSelection::collapsed(
            scope,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: off,
            },
        )
    } else {
        session.selection().clone()
    };
    if !is_legacy_form_control_kind(ctl.control_kind.as_ref()) {
        next_sel.set_selected_sdt(Some(ctl.node_id));
    }
    let _ = session.set_selection(next_sel);
}

pub(super) fn find_first_or_enclosing_para(part: &OoxmlPart, target_id: NodeId) -> Option<NodeId> {
    fn walk_down(elem: &OoxmlElement) -> Option<NodeId> {
        if elem.kind == NodeKind::Paragraph {
            return Some(elem.id);
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_down(c))
    }
    fn walk_enclosing(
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
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| walk_enclosing(c, target, next_p))
    }
    find_element_in_part(part, target_id)
        .and_then(walk_down)
        .or_else(|| walk_enclosing(&part.root, target_id, None))
}

/// Handles a single click on the document canvas against any interactive `SdtControlBox`.
pub fn apply_canvas_form_click(
    session: &mut EditorSession,
    page_index: usize,
    page_pt: (f64, f64),
) -> Option<CanvasFormClickOutcome> {
    let layout = session.ensure_layout().ok()?;
    let ctl = hit_test_sdt_control_at_page_point(layout, page_index, page_pt)?;
    let part_id = find_part_for_node(session.package(), ctl.node_id)
        .unwrap_or_else(|| session.package().main_part_id().clone());
    focus_session_on_sdt_control(session, &part_id, &ctl);
    if session.form_design_mode() {
        return Some(CanvasFormClickOutcome::Focused {
            sdt_id: ctl.node_id,
        });
    }

    match ctl.control_kind.as_ref() {
        "checkbox" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            let req = CommandRequest::new(
                CommandId::new("form.toggleCheckbox").ok()?,
                json!({ "sdtId": ctl.node_id.0 }),
            );
            match session.execute_command(req) {
                Ok(out) => Some(CanvasFormClickOutcome::CheckboxToggled {
                    sdt_id: ctl.node_id,
                    checked: out.data["checked"].as_bool().unwrap_or(false),
                }),
                Err(_) => Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key: "disabledReason.contentLocked",
                }),
            }
        }
        "legacyCheckBox" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            let next_checked = !ctl.checked.unwrap_or(false);
            let req = CommandRequest::new(
                CommandId::new("insert.legacyCheckbox").ok()?,
                json!({ "fldCharId": ctl.node_id.0, "checked": next_checked }),
            );
            match session.execute_command(req) {
                Ok(out) => Some(CanvasFormClickOutcome::CheckboxToggled {
                    sdt_id: ctl.node_id,
                    checked: out.data["checked"].as_bool().unwrap_or(next_checked),
                }),
                Err(err) => Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key: err
                        .disabled_reason_key()
                        .unwrap_or("disabledReason.unavailable"),
                }),
            }
        }
        "dropDownList" | "dropdown" | "comboBox" | "date" => {
            if let Some(reason_key) = sdt_interaction_block_reason(session, &part_id, &ctl) {
                return Some(CanvasFormClickOutcome::Blocked {
                    sdt_id: ctl.node_id,
                    reason_key,
                });
            }
            Some(CanvasFormClickOutcome::OpenPicker(build_picker_for_sdt(
                session, &part_id, page_index, &ctl,
            )))
        }
        _ => Some(CanvasFormClickOutcome::Focused {
            sdt_id: ctl.node_id,
        }),
    }
}

pub(super) fn build_picker_for_sdt(
    session: &EditorSession,
    part_id: &PartId,
    page_index: usize,
    ctl: &SdtControlBox,
) -> InlineFormPickerState {
    let kind = match ctl.control_kind.as_ref() {
        "comboBox" => InlineFormPickerKind::ComboBox,
        "date" => InlineFormPickerKind::Date,
        _ => InlineFormPickerKind::DropDownList,
    };
    let current_value = if ctl.is_placeholder {
        String::new()
    } else {
        ctl.display_value.to_string()
    };
    let full_date = if kind == InlineFormPickerKind::Date {
        list_document_content_controls(session.package())
            .into_iter()
            .find(|s| s.sdt_id == ctl.node_id)
            .and_then(|s| s.full_date)
    } else {
        None
    };
    let input_text = match kind {
        InlineFormPickerKind::Date => full_date
            .map(|d| d.chars().take(10).collect())
            .unwrap_or_else(today_iso_date),
        InlineFormPickerKind::ComboBox => current_value.clone(),
        InlineFormPickerKind::DropDownList => String::new(),
    };
    InlineFormPickerState {
        sdt_id: ctl.node_id,
        part_id: part_id.clone(),
        page_index,
        anchor_rect_pt: ctl.rect,
        kind,
        items: ctl.items.to_vec(),
        current_value,
        date_format: ctl.date_format.clone(),
        input_text,
        validation_error: None,
    }
}

/// Dispatches `insert.setContentControlValue` for a Dropdown or ComboBox inline picker value.
pub fn apply_inline_form_picker_choice(
    session: &mut EditorSession,
    picker: &InlineFormPickerState,
    value: &str,
) -> Result<(), CommandError> {
    let req = CommandRequest::new(
        CommandId::new("insert.setContentControlValue")?,
        json!({
            "sdtId": picker.sdt_id.0,
            "kind": "list",
            "value": value,
        }),
    );
    session.execute_command(req)?;
    Ok(())
}

/// Dispatches `insert.setContentControlValue` for a Date inline picker ISO date (`YYYY-MM-DD`).
pub fn apply_inline_form_picker_date(
    session: &mut EditorSession,
    picker: &InlineFormPickerState,
    raw_date: &str,
) -> Result<(), CommandError> {
    let trimmed = raw_date.trim();
    let (y, m, d) = parse_iso_ymd(trimmed).ok_or_else(|| {
        CommandError::BadRequest(format!("expected YYYY-MM-DD date, got `{trimmed}`"))
    })?;
    let iso_day = format!("{y:04}-{m:02}-{d:02}");
    let formatted = format_date_by_pattern(picker.date_format.as_deref(), y, m, d);
    let req = CommandRequest::new(
        CommandId::new("insert.setContentControlValue")?,
        json!({
            "sdtId": picker.sdt_id.0,
            "kind": "date",
            "fullDate": iso_day,
            "displayText": formatted,
        }),
    );
    session.execute_command(req)?;
    Ok(())
}

pub(super) fn parse_iso_ymd(raw: &str) -> Option<(i32, u32, u32)> {
    let date_part = raw.split('T').next().unwrap_or(raw).trim();
    let mut parts = date_part.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let max_d = match m {
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=max_d).contains(&d).then_some((y, m, d))
}

pub(super) fn format_date_by_pattern(pattern: Option<&str>, y: i32, m: u32, d: u32) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match pattern.map(str::trim) {
        Some("MM/dd/yyyy") => format!("{m:02}/{d:02}/{y:04}"),
        Some("dd/MM/yyyy") => format!("{d:02}/{m:02}/{y:04}"),
        Some("yyyy/MM/dd") => format!("{y:04}/{m:02}/{d:02}"),
        Some("MMMM d, yyyy") => {
            let name = MONTHS
                .get(m.saturating_sub(1) as usize)
                .copied()
                .unwrap_or("");
            format!("{name} {d}, {y:04}")
        }
        _ => format!("{y:04}-{m:02}-{d:02}"),
    }
}

/// Returns today's UTC date formatted as `YYYY-MM-DD`.
#[must_use]
pub fn today_iso_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let days = secs.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

/// Intercepts `Tab` / `Shift+Tab` inside a content control or under `DocumentProtectionEdit::Forms`,
/// advancing focus to `form.nextField` / `form.prevField` in `tabIndex` order.
pub fn try_handle_form_tab_key(
    session: &mut EditorSession,
    forward: bool,
) -> Result<bool, CommandError> {
    if is_canvas_read_only(session) {
        return Ok(false);
    }
    let active_sdt = active_sdt_for_session(session);
    let prot = read_document_protection(session.package());
    let forms_active = prot.enforced && prot.edit == DocumentProtectionEdit::Forms;
    if active_sdt.is_none() && !forms_active {
        return Ok(false);
    }
    let cmd = if forward {
        "form.nextField"
    } else {
        "form.prevField"
    };
    let params = match active_sdt {
        Some(id) => json!({ "fromSdtId": id.0 }),
        None => json!({}),
    };
    let outcome = session.execute_command(CommandRequest::new(CommandId::new(cmd)?, params))?;
    Ok(forms_active || !outcome.data["sdtId"].is_null())
}
