use super::{
    BTreeSet, ChromeMode, CommandError, CommandId, CommandOutcome, CommandRequest, ContextKind,
    DocumentViewMode, EditorSession, HeaderFooterKind, HeaderFooterType, ListKind, NodeId,
    NodeKind, OoxmlElement, PageSpreadMode, ParagraphAlignment, ParagraphComposerMode,
    SLOT_REGISTRY, ShapeSummary, SlotDescriptor, SlotDispatchKind, SlotShape, SlotState,
    StoryScope, TextDirection, Value, XmlNamespace, active_hf_section_and_slot, active_sdt_id,
    build_cascade, build_slot_params, catalog, extract_paragraph_num_pr, find_element_in_part,
    json, num_id_list_kind, read_barcode_spec, read_embedded_object_summary,
    read_paragraph_composer, read_section_hf_state, read_shape_summary, read_smartart_spec,
    resolve_para_with_cascade, selection_in_table, settings_part_id, story_part, story_part_and_id,
};

pub(super) const fn slot(
    id: &'static str,
    dispatch: SlotDispatchKind,
    shape: SlotShape,
    label_key: &'static str,
    tooltip_key: Option<&'static str>,
    command: Option<&'static str>,
    context: Option<ContextKind>,
) -> SlotDescriptor {
    SlotDescriptor {
        id,
        dispatch,
        shape,
        label_key,
        tooltip_key,
        command,
        context,
    }
}

/// Sanitizes a persisted QAT slot list against [`SLOT_REGISTRY`], dropping unknown, contextual,
/// and duplicate entries while preserving user ordering.
#[must_use]
pub fn sanitize_qat_slots(raw: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for id in raw {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(desc) = slot_descriptor(trimmed) else {
            continue;
        };
        if desc.context.is_some() {
            continue;
        }
        if seen.insert(desc.id) {
            out.push(desc.id.to_owned());
        }
    }
    out
}

/// Looks up the static [`SlotDescriptor`] for `slot_id`, if registered.
#[must_use]
pub fn slot_descriptor(slot_id: &str) -> Option<&'static SlotDescriptor> {
    SLOT_REGISTRY.iter().find(|desc| desc.id == slot_id)
}

pub(super) fn not_wired_state(session: &EditorSession) -> SlotState {
    let key = "disabledReason.notWired";
    SlotState {
        enabled: false,
        active: false,
        reason_key: Some(key),
        disabled_reason: catalog(session.locale()).translate(key),
    }
}

pub(super) fn parse_direct_jc_alignment(raw: &str) -> Option<ParagraphAlignment> {
    match raw {
        "left" | "start" => Some(ParagraphAlignment::Left),
        "center" => Some(ParagraphAlignment::Center),
        "right" | "end" => Some(ParagraphAlignment::Right),
        "both" => Some(ParagraphAlignment::Both),
        "distribute" => Some(ParagraphAlignment::Distribute),
        "lowKashida" => Some(ParagraphAlignment::LowKashida),
        "mediumKashida" => Some(ParagraphAlignment::MediumKashida),
        "highKashida" => Some(ParagraphAlignment::HighKashida),
        "thaiDistribute" => Some(ParagraphAlignment::ThaiDistribute),
        _ => None,
    }
}

pub(super) fn active_paragraph_alignment(session: &EditorSession) -> Option<ParagraphAlignment> {
    let story = session.selection().story();
    let part = story_part(session.package(), story)?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    if let Some(direct_jc) = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(|c| c.as_element().filter(|e| e.is_wml("jc")))
                .filter_map(|jc| jc.wml_attr("val").and_then(parse_direct_jc_alignment))
                .next_back()
        })
    {
        return Some(direct_jc);
    }
    let cascade = build_cascade(session);
    Some(resolve_para_with_cascade(&cascade, para).alignment)
}

pub(super) fn active_list_kind(session: &EditorSession) -> Option<ListKind> {
    let story = session.selection().story();
    let part = story_part(session.package(), story)?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    let (num_id, _) = extract_paragraph_num_pr(para)?;
    Some(num_id_list_kind(session, &num_id).unwrap_or(ListKind::Ordered))
}

pub(super) fn wml_flag_is_enabled(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| v != "0" && v != "false")
}

pub(super) fn is_even_and_odd_headers_enabled(session: &EditorSession) -> bool {
    let Some(settings_id) = settings_part_id(session.package()) else {
        return false;
    };
    let Some(part) = session.package().part(&settings_id) else {
        return false;
    };
    part.root
        .children
        .iter()
        .filter_map(|c| c.as_element())
        .find(|e| e.is_wml("evenAndOddHeaders"))
        .is_some_and(|e| wml_flag_is_enabled(e))
}

pub(super) fn is_different_first_page_enabled(session: &EditorSession) -> bool {
    let (sec_idx, _) = active_hf_section_and_slot(session);
    read_section_hf_state(session.package(), sec_idx).different_first_page
}

pub(super) fn is_link_to_previous_enabled(session: &EditorSession) -> bool {
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    if sec_idx == 0 {
        return false;
    }
    let (kind, hf_type) = slot_opt
        .map_or((HeaderFooterKind::Header, HeaderFooterType::Default), |s| {
            (s.0, s.1)
        });
    read_section_hf_state(session.package(), sec_idx)
        .slot(kind, hf_type)
        .linked_to_previous
}

pub(super) fn active_equation_node_id(session: &EditorSession) -> Option<NodeId> {
    let part = story_part(session.package(), session.selection().story())?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)?;
    let mut stack = vec![para];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
        {
            return Some(elem.id);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

pub(super) fn equation_remove_params(
    session: &EditorSession,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    if let Some(Value::Object(map)) = value {
        return Ok(Value::Object(map));
    }
    let id = active_equation_node_id(session)
        .ok_or_else(|| CommandError::BadRequest("no equation found at selection".to_owned()))?;
    Ok(json!({ "equationId": id.0 }))
}

pub(super) fn header_footer_distance_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    let (sec_idx, _) = active_hf_section_and_slot(session);
    let key = if slot_id == "headerFooter.headerDistance" {
        "headerDistanceTwips"
    } else {
        "footerDistanceTwips"
    };
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires a twips value or parameters object"
        ))),
        Some(Value::Object(mut map)) => {
            map.entry("action".to_owned())
                .or_insert_with(|| Value::String("setDistances".to_owned()));
            map.entry("sectionIndex".to_owned())
                .or_insert_with(|| json!(sec_idx));
            Ok(Value::Object(map))
        }
        Some(Value::Number(n)) => Ok(json!({
            "action": "setDistances",
            "sectionIndex": sec_idx,
            key: n,
        })),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn header_footer_contextual_params(
    session: &EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<Value, CommandError> {
    if matches!(
        slot_id,
        "headerFooter.headerDistance" | "headerFooter.footerDistance"
    ) {
        return header_footer_distance_params(session, slot_id, value);
    }
    if let Some(Value::Object(map)) = value {
        return Ok(Value::Object(map));
    }
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    let (active_kind, active_type) = slot_opt
        .map_or((HeaderFooterKind::Header, HeaderFooterType::Default), |s| {
            (s.0, s.1)
        });
    let kind_str = match active_kind {
        HeaderFooterKind::Header => "header",
        HeaderFooterKind::Footer => "footer",
    };
    let type_str = active_type.as_wml_str();
    match slot_id {
        "headerFooter.differentFirstPage" => {
            let next = !is_different_first_page_enabled(session);
            Ok(
                json!({ "action": "setOptions", "sectionIndex": sec_idx, "differentFirstPage": next }),
            )
        }
        "headerFooter.differentOddEven" => {
            let next = !is_even_and_odd_headers_enabled(session);
            Ok(
                json!({ "action": "setOptions", "sectionIndex": sec_idx, "evenAndOddHeaders": next }),
            )
        }
        "headerFooter.linkToPrevious" => {
            let action = if is_link_to_previous_enabled(session) {
                "unlinkFromPrevious"
            } else {
                "linkToPrevious"
            };
            Ok(json!({
                "action": action,
                "sectionIndex": sec_idx,
                "kind": kind_str,
                "type": type_str
            }))
        }
        "headerFooter.goToHeader" => Ok(json!({ "action": "goToHeader" })),
        "headerFooter.goToFooter" => Ok(json!({ "action": "goToFooter" })),
        "headerFooter.prevSection" => Ok(json!({ "action": "prevSection" })),
        "headerFooter.nextSection" => Ok(json!({ "action": "nextSection" })),
        "headerFooter.removeHeader" => Ok(json!({
            "action": "delete",
            "sectionIndex": sec_idx,
            "kind": "header",
            "type": type_str
        })),
        "headerFooter.removeFooter" => Ok(json!({
            "action": "delete",
            "sectionIndex": sec_idx,
            "kind": "footer",
            "type": type_str
        })),
        "headerFooter.close" => Ok(json!({ "action": "close" })),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported contextual header/footer slot `{slot_id}`"
        ))),
    }
}

pub(super) fn resolve_slot_active(
    session: &EditorSession,
    slot_id: &str,
    cmd_active: bool,
) -> bool {
    match slot_id {
        "paragraph.alignLeft" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Left)
        }
        "paragraph.alignCenter" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Center)
        }
        "paragraph.alignRight" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Right)
        }
        "paragraph.alignJustify" => {
            active_paragraph_alignment(session) == Some(ParagraphAlignment::Both)
        }
        "paragraph.listBullet" => active_list_kind(session) == Some(ListKind::Bullet),
        "paragraph.listOrdered" => active_list_kind(session) == Some(ListKind::Ordered),
        "headerFooter.differentFirstPage" => is_different_first_page_enabled(session),
        "headerFooter.differentOddEven" => is_even_and_odd_headers_enabled(session),
        "headerFooter.linkToPrevious" => is_link_to_previous_enabled(session),
        "view.printLayout" => session.view_mode() == DocumentViewMode::PrintLayout,
        "view.webLayout" => session.view_mode() == DocumentViewMode::WebLayout,
        "view.draftView" => session.view_mode() == DocumentViewMode::Draft,
        "view.outlineView" => session.view_mode() == DocumentViewMode::Outline,
        "view.readMode" => session.view_mode() == DocumentViewMode::ReadMode,
        "view.printPreview" => session.view_mode() == DocumentViewMode::PrintPreview,
        "view.singlePage" => session.page_spread_mode() == PageSpreadMode::SinglePage,
        "view.multiPage" => session.page_spread_mode() == PageSpreadMode::MultiPage,
        "view.bookView" => session.page_spread_mode() == PageSpreadMode::BookView,
        "view.chrome_mode" => session.chrome_mode() == ChromeMode::ClassicMenus,
        "view.direction" => session.direction() == TextDirection::Rtl,
        "layout.paragraphComposer" => {
            read_paragraph_composer(session.package()) == ParagraphComposerMode::MultiLine
        }
        "master.showDocument" | "master.expandCollapse" => session.is_master_expanded(),
        "master.toggleLock" => active_selection_subdoc_locked(session),
        _ => cmd_active,
    }
}

pub(super) fn active_selection_subdoc_info(session: &EditorSession) -> Option<(&str, bool)> {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return None;
    }
    let pid = session.ordered_selection().start.paragraph_id;
    session
        .owning_subdoc_for_node(pid)
        .map(|entry| (entry.rel_id.as_str(), entry.locked))
}

pub(super) fn active_selection_subdoc_locked(session: &EditorSession) -> bool {
    active_selection_subdoc_info(session).is_some_and(|(_, locked)| locked)
}

pub(super) fn active_selection_allows_subdoc_split(session: &EditorSession) -> bool {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return false;
    }
    let pid = session.ordered_selection().start.paragraph_id;
    let Some(entry) = session.owning_subdoc_for_node(pid) else {
        return false;
    };
    if entry.locked || entry.os_read_only || entry.owned_block_ids.len() < 2 {
        return false;
    }
    let Some(body) = crate::commands::outline::find_body_element(session.package()) else {
        return false;
    };
    let movable_len = crate::commands::outline::body_movable_len(body);
    let Some(idx) = crate::commands::outline::find_body_child_index(body, movable_len, pid) else {
        return false;
    };
    let Some(block_id) = body
        .children
        .get(idx)
        .and_then(|n| n.as_element())
        .map(|e| e.id)
    else {
        return false;
    };
    entry
        .owned_block_ids
        .iter()
        .position(|&id| id == block_id)
        .is_some_and(|pos| pos > 0)
}

pub(super) fn hf_slot_enabled(session: &EditorSession, slot_id: &str) -> bool {
    let (sec_idx, slot_opt) = active_hf_section_and_slot(session);
    match slot_id {
        "headerFooter.linkToPrevious" | "headerFooter.prevSection" => sec_idx > 0,
        "headerFooter.nextSection" => {
            let count = read_section_hf_state(session.package(), 0).section_count;
            sec_idx + 1 < count
        }
        "headerFooter.goToHeader" => slot_opt
            .as_ref()
            .is_none_or(|(k, _, _)| *k != HeaderFooterKind::Header),
        "headerFooter.goToFooter" => slot_opt
            .as_ref()
            .is_none_or(|(k, _, _)| *k != HeaderFooterKind::Footer),
        "headerFooter.close" => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        _ => true,
    }
}

pub(super) fn selected_shape_summary(session: &EditorSession) -> Option<ShapeSummary> {
    let drawing_id = session.selection().selected_drawing()?;
    let (part_id, _) = story_part_and_id(session.package(), session.selection().story())?;
    read_shape_summary(session.package(), &part_id, drawing_id)
}

/// Returns `true` when the currently selected drawing is a `<wps:wsp>` vector shape or text box.
#[must_use]
pub fn selected_drawing_is_shape(session: &EditorSession) -> bool {
    selected_shape_summary(session).is_some()
}

/// Returns `true` when the currently selected drawing is a SmartArt (`dgm:relIds`) diagram.
#[must_use]
pub fn selected_drawing_is_smartart(session: &EditorSession) -> bool {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((part_id, _)) = story_part_and_id(session.package(), session.selection().story())
    else {
        return false;
    };
    read_smartart_spec(session.package(), &part_id, drawing_id).is_some()
}

/// Returns `true` when the currently selected drawing carries lossless barcode metadata (`ROCX_BARCODE_EXT_URI`).
#[must_use]
pub fn selected_drawing_is_barcode(session: &EditorSession) -> bool {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((_, part)) = story_part_and_id(session.package(), session.selection().story()) else {
        return false;
    };
    find_element_in_part(part, drawing_id).is_some_and(|elem| read_barcode_spec(elem).is_some())
}

/// Returns `true` when the currently selected node is an inert `<w:object>` (`NodeKind::EmbeddedObject`).
#[must_use]
pub fn selected_drawing_is_embedded_object(session: &EditorSession) -> bool {
    let Some(node_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((_, part)) = story_part_and_id(session.package(), session.selection().story()) else {
        return false;
    };
    find_element_in_part(part, node_id).is_some_and(|elem| elem.kind == NodeKind::EmbeddedObject)
}

/// Returns `true` when the currently selected node is an inert `<w:object>` or embedded/online media card.
#[must_use]
pub fn selected_drawing_is_media_or_ole(session: &EditorSession) -> bool {
    let Some(node_id) = session.selection().selected_drawing() else {
        return false;
    };
    let Some((part_id, part)) = story_part_and_id(session.package(), session.selection().story())
    else {
        return false;
    };
    find_element_in_part(part, node_id).is_some_and(|elem| {
        read_embedded_object_summary(session.package(), &part_id, elem, None).is_some()
    })
}

pub(super) fn elem_contains_omml_node(root: &OoxmlElement) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
        {
            return true;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

pub(super) fn selection_in_equation_scope(session: &EditorSession) -> bool {
    let ordered = session.ordered_selection();
    let Some(part) = session.package().part(&ordered.start.part_id) else {
        return false;
    };
    if find_element_in_part(part, ordered.start.paragraph_id).is_some_and(elem_contains_omml_node) {
        return true;
    }
    ordered.end.paragraph_id != ordered.start.paragraph_id
        && session
            .package()
            .part(&ordered.end.part_id)
            .and_then(|p| find_element_in_part(p, ordered.end.paragraph_id))
            .is_some_and(elem_contains_omml_node)
}

/// Returns `true` when `context` is active for `session`'s current selection and story.
#[must_use]
pub fn context_is_active(session: &EditorSession, context: ContextKind) -> bool {
    match context {
        ContextKind::Table => selection_in_table(session),
        ContextKind::Picture => {
            session.selection().selected_drawing().is_some()
                && !selected_drawing_is_shape(session)
                && !selected_drawing_is_smartart(session)
                && !selected_drawing_is_media_or_ole(session)
        }
        ContextKind::HeaderFooter => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        ContextKind::Equation => selection_in_equation_scope(session),
        ContextKind::Shape => selected_drawing_is_shape(session),
    }
}

pub(super) fn slot_context_disabled_reason(
    session: &EditorSession,
    slot_id: &str,
    context: Option<ContextKind>,
) -> Option<&'static str> {
    if !hf_slot_enabled(session, slot_id) {
        return Some("disabledReason.unavailable");
    }
    if matches!(slot_id, "form.properties" | "form.removeControl")
        && active_sdt_id(session).is_none()
    {
        return Some("disabledReason.noContentControl");
    }
    match slot_id {
        "master.expandCollapse" => {
            if !session.is_master_expanded()
                && rocx_store::list_master_subdocs(session.package()).is_empty()
            {
                return Some("disabledReason.unavailable");
            }
        }
        "master.unlinkSubDocument" => {
            if session.is_master_expanded()
                || rocx_store::list_master_subdocs(session.package()).is_empty()
            {
                return Some("disabledReason.unavailable");
            }
        }
        "master.mergeSubDocuments" => {
            let count = if session.is_master_expanded() {
                session.master_expansion_state().entries.len()
            } else {
                rocx_store::list_master_subdocs(session.package()).len()
            };
            if count < 2 {
                return Some("disabledReason.unavailable");
            }
        }
        "master.splitSubDocument" if !active_selection_allows_subdoc_split(session) => {
            return Some("disabledReason.unavailable");
        }
        "master.toggleLock" if active_selection_subdoc_info(session).is_none() => {
            return Some("disabledReason.unavailable");
        }
        _ => {}
    }
    let ok = match context {
        Some(ContextKind::Shape) => {
            if !selected_drawing_is_shape(session) {
                false
            } else if slot_id == "shape.unlinkTextBox" {
                selected_shape_summary(session).is_some_and(|s| s.linked_txbx_id.is_some())
            } else {
                true
            }
        }
        Some(ContextKind::Picture) => {
            !selected_drawing_is_shape(session)
                && !selected_drawing_is_smartart(session)
                && !selected_drawing_is_media_or_ole(session)
        }
        _ => true,
    };
    (!ok).then_some("disabledReason.unavailable")
}

/// Queries live engine-derived [`SlotState`] for `slot_id` against `session`.
#[must_use]
pub fn slot_state(session: &EditorSession, slot_id: &str) -> SlotState {
    let Some(desc) = slot_descriptor(slot_id) else {
        return not_wired_state(session);
    };
    let Some(cmd_str) = desc.command else {
        return not_wired_state(session);
    };
    let Ok(cmd_id) = CommandId::new(cmd_str) else {
        return not_wired_state(session);
    };
    let cmd_state = session.can_execute(&cmd_id);
    if cmd_state.enabled
        && let Some(key) = slot_context_disabled_reason(session, slot_id, desc.context)
    {
        return SlotState {
            enabled: false,
            active: false,
            reason_key: Some(key),
            disabled_reason: catalog(session.locale()).translate(key),
        };
    }
    let active = if cmd_state.enabled {
        resolve_slot_active(session, slot_id, cmd_state.active)
    } else {
        false
    };
    SlotState {
        enabled: cmd_state.enabled,
        active,
        reason_key: cmd_state.reason_key,
        disabled_reason: cmd_state.reason,
    }
}

/// Dispatches `slot_id` with optional `value` against `session` via [`EditorSession::execute_command`].
pub fn execute_slot(
    session: &mut EditorSession,
    slot_id: &str,
    value: Option<Value>,
) -> Result<CommandOutcome, CommandError> {
    let Some(desc) = slot_descriptor(slot_id) else {
        return Err(CommandError::UnknownCommand(slot_id.to_owned()));
    };
    let cmd_str = if desc.id == "master.expandCollapse" {
        if session.is_master_expanded() {
            "master.collapseSubDocuments"
        } else {
            "master.expandSubDocuments"
        }
    } else {
        let Some(cmd) = desc.command else {
            return Err(CommandError::UnknownCommand(slot_id.to_owned()));
        };
        cmd
    };
    let cmd_id = CommandId::new(cmd_str)?;
    let params = build_slot_params(session, desc.id, value)?;
    session.execute_command(CommandRequest::new(cmd_id, params))
}

pub(super) fn require_scalar_or_object(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
    allow_bool: bool,
    allow_number: bool,
    allow_string: bool,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Err(CommandError::BadRequest(format!(
            "slot `{slot_id}` requires a value or parameters object"
        ))),
        Some(Value::Object(map)) => Ok(Value::Object(map)),
        Some(Value::Bool(b)) if allow_bool => Ok(json!({ key: b })),
        Some(Value::Number(n)) if allow_number => Ok(json!({ key: n })),
        Some(Value::String(s)) if allow_string => Ok(json!({ key: s })),
        Some(_) => Err(CommandError::BadRequest(format!(
            "unsupported value type for slot `{slot_id}`"
        ))),
    }
}

pub(super) fn wrap_scalar_or_object(
    slot_id: &str,
    key: &str,
    value: Option<Value>,
    allow_bool: bool,
    allow_number: bool,
    allow_string: bool,
) -> Result<Value, CommandError> {
    match value {
        None | Some(Value::Null) => Ok(json!({})),
        other => {
            require_scalar_or_object(slot_id, key, other, allow_bool, allow_number, allow_string)
        }
    }
}
