//! Word-style Outline commands: promote, demote, demoteToBody, moveUp, and moveDown.

use std::collections::BTreeMap;

use rocx_contracts::NodeId;
use rocx_layout::StyleCascade;
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty, StoreRejection, StoryScope,
    StyleKind, TransactionOptions, TreeDocOp, list_styles, ops::find_element_in_part,
};
use serde_json::{Value, json};

use super::formatting::{build_cascade, extract_paragraph_d8, remove_props, selected_paragraphs};
use super::{
    RegisteredCommand, check_selection_editable, enabled_state, localized_disabled,
    localized_reason, obj_or_empty, register_cmd,
};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "outline.promote",
        true,
        true,
        can_outline_promote,
        exec_outline_promote,
    );
    register_cmd(
        entries,
        "outline.demote",
        true,
        true,
        can_outline_demote,
        exec_outline_demote,
    );
    register_cmd(
        entries,
        "outline.demoteToBody",
        true,
        true,
        can_outline_demote_to_body,
        exec_outline_demote_to_body,
    );
    register_cmd(
        entries,
        "outline.moveUp",
        true,
        true,
        can_outline_move_up,
        exec_outline_move_up,
    );
    register_cmd(
        entries,
        "outline.moveDown",
        true,
        true,
        can_outline_move_down,
        exec_outline_move_down,
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveDirection {
    Up,
    Down,
}

/// Builds a map of `style_id -> heading_level (1..=9)` from `word/styles.xml` names and IDs.
#[must_use]
pub fn build_style_heading_fallbacks(pkg: &OoxmlPackage) -> BTreeMap<String, u8> {
    let mut map = BTreeMap::new();
    for def in list_styles(pkg) {
        if def.kind != StyleKind::Paragraph {
            continue;
        }
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            map.insert(def.style_id, lvl);
        }
    }
    map
}

/// Parses `"Heading1"` or `"heading 1"` (`1..=9`) into an outline heading level.
#[must_use]
pub fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=9).contains(&n).then_some(n)
}

fn find_direct_ppr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .map(std::ops::Deref::deref)
}

fn direct_ppr_disables_outline(para: &OoxmlElement) -> bool {
    let Some(ppr) = find_direct_ppr(para) else {
        return false;
    };
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("outlineLvl"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .is_some_and(|lvl| lvl >= 9)
}

/// Resolves a paragraph's effective 1-based outline level (`Some(1..=9)` or `None` for body text).
#[must_use]
pub fn resolve_paragraph_outline_level(
    para: &OoxmlElement,
    cascade: &StyleCascade,
    style_fallbacks: &BTreeMap<String, u8>,
) -> Option<u8> {
    let ppr = find_direct_ppr(para);
    let p_style_id = ppr.and_then(|pr| {
        pr.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    let resolved = cascade.resolve_paragraph(p_style_id, ppr, None);
    if let Some(lvl) = resolved.outline_level {
        return (lvl <= 8).then_some(lvl + 1);
    }
    if direct_ppr_disables_outline(para) {
        return None;
    }
    let style_id = resolved.style_id.as_deref()?;
    style_fallbacks
        .get(style_id)
        .copied()
        .or_else(|| heading_level_from_style_label(style_id))
}

pub(crate) fn find_body_element(pkg: &OoxmlPackage) -> Option<&OoxmlElement> {
    pkg.main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .map(std::ops::Deref::deref)
}

pub(crate) fn body_movable_len(body: &OoxmlElement) -> usize {
    body.children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(body.children.len())
}

fn subtree_contains_node(node: &OoxmlNode, target: NodeId) -> bool {
    if node.id() == target {
        return true;
    }
    let OoxmlNode::Element(elem) = node else {
        return false;
    };
    let mut stack: Vec<&OoxmlElement> = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.id == target {
            return true;
        }
        for child in &cur.children {
            match child {
                OoxmlNode::Element(ce) => stack.push(ce),
                OoxmlNode::Text(t) if t.id == target => return true,
                OoxmlNode::Text(_) => {}
            }
        }
    }
    false
}

pub(crate) fn find_body_child_index(
    body: &OoxmlElement,
    movable_len: usize,
    para_id: NodeId,
) -> Option<usize> {
    body.children[..movable_len]
        .iter()
        .position(|child| subtree_contains_node(child, para_id))
}

fn child_outline_level(
    node: &OoxmlNode,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> Option<u8> {
    let elem = node.as_element()?;
    if elem.kind != NodeKind::Paragraph {
        return None;
    }
    resolve_paragraph_outline_level(elem, cascade, fallbacks)
}

/// Computes the contiguous `[start_index, end_index)` subtree span inside `body.children`
/// anchored at `anchor_child_idx` (never extending past a trailing `<w:sectPr>`).
#[must_use]
pub fn compute_outline_subtree_range(
    body: &OoxmlElement,
    anchor_child_idx: usize,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> Option<(usize, usize)> {
    let movable_len = body_movable_len(body);
    if anchor_child_idx >= movable_len {
        return None;
    }
    let Some(anchor_level) =
        child_outline_level(&body.children[anchor_child_idx], cascade, fallbacks)
    else {
        return Some((anchor_child_idx, anchor_child_idx + 1));
    };
    let mut end_index = anchor_child_idx + 1;
    while end_index < movable_len {
        if let Some(next_lvl) = child_outline_level(&body.children[end_index], cascade, fallbacks)
            && next_lvl <= anchor_level
        {
            break;
        }
        end_index += 1;
    }
    Some((anchor_child_idx, end_index))
}

fn compute_move_up_target(
    body: &OoxmlElement,
    start_index: usize,
    anchor_level: Option<u8>,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> Option<usize> {
    if start_index == 0 {
        return None;
    }
    let Some(lvl) = anchor_level else {
        return Some(start_index - 1);
    };
    let nearest = (0..start_index).rev().find_map(|idx| {
        child_outline_level(&body.children[idx], cascade, fallbacks).map(|h_lvl| (idx, h_lvl))
    });
    let Some((nearest_idx, nearest_lvl)) = nearest else {
        return Some(start_index - 1);
    };
    if nearest_lvl < lvl {
        return Some(start_index - 1);
    }
    if nearest_lvl == lvl {
        return Some(nearest_idx);
    }
    let mut best = nearest_idx;
    for idx in (0..nearest_idx).rev() {
        if let Some(h_lvl) = child_outline_level(&body.children[idx], cascade, fallbacks) {
            if h_lvl == lvl {
                return Some(idx);
            }
            if h_lvl < lvl {
                return Some(best);
            }
            best = idx;
        }
    }
    Some(best)
}

fn compute_move_down_target(
    body: &OoxmlElement,
    end_index: usize,
    movable_len: usize,
    anchor_level: Option<u8>,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> Option<usize> {
    if end_index >= movable_len {
        return None;
    }
    let Some(lvl) = anchor_level else {
        return Some(end_index + 1);
    };
    let mut target = end_index + 1;
    while target < movable_len {
        if let Some(next_lvl) = child_outline_level(&body.children[target], cascade, fallbacks)
            && next_lvl <= lvl
        {
            break;
        }
        target += 1;
    }
    Some(target)
}

fn plan_outline_move(
    session: &EditorSession,
    dir: MoveDirection,
) -> Result<(usize, usize, usize), &'static str> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err("disabledReason.unavailable");
    }
    let body = find_body_element(session.package()).ok_or("disabledReason.unavailable")?;
    let movable_len = body_movable_len(body);
    let ordered = session.ordered_selection();
    let anchor_idx = find_body_child_index(body, movable_len, ordered.start.paragraph_id)
        .ok_or("disabledReason.unavailable")?;

    let cascade = build_cascade(session);
    let fallbacks = build_style_heading_fallbacks(session.package());
    let (start_index, end_index) =
        compute_outline_subtree_range(body, anchor_idx, &cascade, &fallbacks)
            .ok_or("disabledReason.unavailable")?;
    let anchor_level = child_outline_level(&body.children[anchor_idx], &cascade, &fallbacks);

    let target_index = match dir {
        MoveDirection::Up => {
            compute_move_up_target(body, start_index, anchor_level, &cascade, &fallbacks)
        }
        MoveDirection::Down => compute_move_down_target(
            body,
            end_index,
            movable_len,
            anchor_level,
            &cascade,
            &fallbacks,
        ),
    }
    .ok_or("disabledReason.unavailable")?;

    Ok((start_index, end_index, target_index))
}

fn target_heading_style_id(pkg: &OoxmlPackage, level: u8) -> String {
    let canonical = format!("Heading{level}");
    let expected_name = format!("heading {level}");
    let styles = list_styles(pkg);
    if styles
        .iter()
        .any(|d| d.kind == StyleKind::Paragraph && d.style_id == canonical)
    {
        return canonical;
    }
    if let Some(found) = styles.iter().find(|d| {
        d.kind == StyleKind::Paragraph
            && (d.style_id.eq_ignore_ascii_case(&canonical)
                || d.name.trim().eq_ignore_ascii_case(&expected_name))
    }) {
        return found.style_id.clone();
    }
    canonical
}

fn target_normal_style_id(pkg: &OoxmlPackage) -> String {
    let styles = list_styles(pkg);
    if styles
        .iter()
        .any(|d| d.kind == StyleKind::Paragraph && d.style_id == "Normal")
    {
        return "Normal".to_owned();
    }
    if let Some(def) = styles
        .iter()
        .find(|d| d.kind == StyleKind::Paragraph && d.is_default)
    {
        return def.style_id.clone();
    }
    "Normal".to_owned()
}

fn preceding_heading_level(
    body: &OoxmlElement,
    para_id: NodeId,
    cascade: &StyleCascade,
    fallbacks: &BTreeMap<String, u8>,
) -> u8 {
    let movable_len = body_movable_len(body);
    let Some(idx) = find_body_child_index(body, movable_len, para_id) else {
        return 1;
    };
    (0..idx)
        .rev()
        .find_map(|i| child_outline_level(&body.children[i], cascade, fallbacks))
        .unwrap_or(1)
}

fn can_outline_promote(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    let ordered = session.ordered_selection();
    let Ok(para_ids) = selected_paragraphs(session, &StoryScope::Body, &ordered) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    let cascade = build_cascade(session);
    let fallbacks = session.cached_style_heading_fallbacks();
    let any_promotable = para_ids.iter().any(|&pid| {
        session
            .find_story_element(&StoryScope::Body, pid)
            .is_some_and(|para| {
                resolve_paragraph_outline_level(para, &cascade, &fallbacks) != Some(1)
            })
    });
    if any_promotable {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.outermostLevel")
    }
}

fn can_outline_demote(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    let ordered = session.ordered_selection();
    let Ok(para_ids) = selected_paragraphs(session, &StoryScope::Body, &ordered) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    let cascade = build_cascade(session);
    let fallbacks = session.cached_style_heading_fallbacks();
    let any_demotable = para_ids.iter().any(|&pid| {
        session
            .find_story_element(&StoryScope::Body, pid)
            .is_some_and(|para| {
                matches!(
                    resolve_paragraph_outline_level(para, &cascade, &fallbacks),
                    Some(1..=8)
                )
            })
    });
    if any_demotable {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.cannotIndentFurther")
    }
}

fn can_outline_demote_to_body(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    let ordered = session.ordered_selection();
    let Ok(para_ids) = selected_paragraphs(session, &StoryScope::Body, &ordered) else {
        return localized_disabled(session, "disabledReason.unavailable");
    };
    let cascade = build_cascade(session);
    let fallbacks = session.cached_style_heading_fallbacks();
    let any_heading = para_ids.iter().any(|&pid| {
        session
            .find_story_element(&StoryScope::Body, pid)
            .is_some_and(|para| {
                resolve_paragraph_outline_level(para, &cascade, &fallbacks).is_some()
            })
    });
    if any_heading {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_outline_move_up(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    match plan_outline_move(session, MoveDirection::Up) {
        Ok(_) => enabled_state(false),
        Err(reason_key) => localized_disabled(session, reason_key),
    }
}

fn can_outline_move_down(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    match plan_outline_move(session, MoveDirection::Down) {
        Ok(_) => enabled_state(false),
        Err(reason_key) => localized_disabled(session, reason_key),
    }
}

fn require_body_editable(session: &EditorSession) -> Result<(), CommandError> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.unavailable"),
        )));
    }
    if let Some(reason_key) = check_selection_editable(session) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, reason_key),
        )));
    }
    Ok(())
}

fn exec_outline_promote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    require_body_editable(session)?;
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &StoryScope::Body, &ordered)?;
    let ops = build_promote_ops(session, &para_ids)?;
    if ops.is_empty() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.outermostLevel"),
        )));
    }
    let count = ops.len();
    session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "updated": count })))
}

fn build_promote_ops(
    session: &EditorSession,
    para_ids: &[NodeId],
) -> Result<Vec<TreeDocOp>, CommandError> {
    let cascade = build_cascade(session);
    let fallbacks = build_style_heading_fallbacks(session.package());
    let part = session.package().main_part();
    let body = find_body_element(session.package()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
            session,
            "disabledReason.unavailable",
        )))
    })?;
    let mut ops = Vec::new();
    for &pid in para_ids {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let target_lvl = match resolve_paragraph_outline_level(para, &cascade, &fallbacks) {
            Some(1) => continue,
            Some(lvl) => lvl - 1,
            None => preceding_heading_level(body, pid, &cascade, &fallbacks),
        };
        let mut props = extract_paragraph_d8(para);
        apply_heading_level_props(session.package(), &mut props, target_lvl);
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: pid,
            properties: props,
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }
    Ok(ops)
}

fn exec_outline_demote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    require_body_editable(session)?;
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &StoryScope::Body, &ordered)?;
    let ops = build_demote_ops(session, &para_ids);
    if ops.is_empty() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.cannotIndentFurther"),
        )));
    }
    let count = ops.len();
    session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "updated": count })))
}

fn build_demote_ops(session: &EditorSession, para_ids: &[NodeId]) -> Vec<TreeDocOp> {
    let cascade = build_cascade(session);
    let fallbacks = build_style_heading_fallbacks(session.package());
    let part = session.package().main_part();
    let mut ops = Vec::new();
    for &pid in para_ids {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let Some(lvl) = resolve_paragraph_outline_level(para, &cascade, &fallbacks) else {
            continue;
        };
        if lvl >= 9 {
            continue;
        }
        let mut props = extract_paragraph_d8(para);
        apply_heading_level_props(session.package(), &mut props, lvl + 1);
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: pid,
            properties: props,
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }
    ops
}

fn exec_outline_demote_to_body(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    require_body_editable(session)?;
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &StoryScope::Body, &ordered)?;
    let ops = build_demote_to_body_ops(session, &para_ids);
    if ops.is_empty() {
        return Ok((false, json!({ "updated": 0 })));
    }
    let count = ops.len();
    session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "updated": count })))
}

fn build_demote_to_body_ops(session: &EditorSession, para_ids: &[NodeId]) -> Vec<TreeDocOp> {
    let cascade = build_cascade(session);
    let fallbacks = build_style_heading_fallbacks(session.package());
    let part = session.package().main_part();
    let normal_style = target_normal_style_id(session.package());
    let mut ops = Vec::new();
    for &pid in para_ids {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        if resolve_paragraph_outline_level(para, &cascade, &fallbacks).is_none() {
            continue;
        }
        let mut props = extract_paragraph_d8(para);
        remove_props(&mut props, &["pStyle", "outlineLvl"]);
        props.push(OoxmlProperty::val("pStyle", normal_style.as_str()));
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: pid,
            properties: props,
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }
    ops
}

fn apply_heading_level_props(pkg: &OoxmlPackage, props: &mut Vec<OoxmlProperty>, target_level: u8) {
    let style_id = target_heading_style_id(pkg, target_level);
    remove_props(props, &["pStyle", "outlineLvl"]);
    props.push(OoxmlProperty::val("pStyle", style_id));
    props.push(OoxmlProperty::val(
        "outlineLvl",
        (target_level.saturating_sub(1)).to_string(),
    ));
}

fn exec_outline_move_up(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_outline_move(session, params, MoveDirection::Up)
}

fn exec_outline_move_down(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_outline_move(session, params, MoveDirection::Down)
}

fn exec_outline_move(
    session: &mut EditorSession,
    params: &Value,
    dir: MoveDirection,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    require_body_editable(session)?;
    let (start_index, end_index, target_index) =
        plan_outline_move(session, dir).map_err(|key| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session, key,
            )))
        })?;

    let ordered = session.ordered_selection();
    let end_inside_subtree = ordered.start.paragraph_id == ordered.end.paragraph_id
        || find_body_element(session.package()).is_some_and(|body| {
            body.children[start_index..end_index]
                .iter()
                .any(|node| subtree_contains_node(node, ordered.end.paragraph_id))
        });

    let next_selection = if end_inside_subtree {
        session.selection().clone()
    } else {
        DocumentSelection::collapsed(StoryScope::Body, ordered.start.clone())
    };
    let sel_before = session.final_selection_mark();
    let mut opts = TransactionOptions::interactive();
    opts.selection_before = Some(sel_before);
    opts.selection_after = Some(sel_before);

    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::MoveBodyBlockRange {
            start_index,
            end_index,
            target_index,
        }],
        opts,
    )?;
    session.set_selection(next_selection)?;
    Ok((
        true,
        json!({
            "startIndex": start_index,
            "endIndex": end_index,
            "targetIndex": target_index,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, NodeKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage,
        REL_TYPE_FOOTER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
        StoryScope, WML_NS, project_final_paragraph_text, write_zip_deterministic,
    };
    use serde_json::json;

    use super::{compute_outline_subtree_range, heading_level_from_style_label};
    use crate::commands::formatting::build_cascade;
    use crate::commands::outline::build_style_heading_fallbacks;
    use crate::{CommandRequest, DocumentSelection, EditorSession, SessionConfig, slot_state};

    fn cmd(id: &str) -> CommandId {
        CommandId::new(id).expect("valid CommandId")
    }

    fn pkg_with_footer(body_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading8"><w:name w:val="heading 8"/><w:pPr><w:outlineLvl w:val="7"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading9"><w:name w:val="heading 9"/><w:pPr><w:outlineLvl w:val="8"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let footer =
            format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Footer</w:t></w:r></w:p></w:ftr>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:footerReference w:type="default" r:id="rId3"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/footer1.xml".to_owned(), footer.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    fn body_paras(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
        session.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::Paragraph)
            .map(|p| p.id)
            .collect()
    }

    fn select(session: &mut EditorSession, pid: rocx_contracts::NodeId) {
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
    }

    #[test]
    fn outline_edge_cases_cover_normal_promotion_level_bounds_and_non_body_stories() {
        assert_eq!(heading_level_from_style_label("Heading1"), Some(1));
        assert_eq!(heading_level_from_style_label("heading 9"), Some(9));
        assert_eq!(heading_level_from_style_label("Heading10"), None);
        assert_eq!(heading_level_from_style_label("Normal"), None);

        let pkg = pkg_with_footer(
            r#"
            <w:p><w:r><w:t>Leading Body</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2 First</w:t></w:r></w:p>
            <w:p><w:r><w:t>Trailing Body</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading8"/></w:pPr><w:r><w:t>H8</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading9"/></w:pPr><w:r><w:t>H9</w:t></w:r></w:p>
            "#,
        );
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let ids = body_paras(&session);

        // Out-of-bounds anchor index returns None.
        let body_el = session.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            compute_outline_subtree_range(
                body_el,
                99,
                &build_cascade(&session),
                &build_style_heading_fallbacks(session.package())
            ),
            None
        );

        // Promoting leading body text (no preceding heading) promotes to Heading1.
        select(&mut session, ids[0]);
        assert!(slot_state(&session, "outline.promote").enabled);
        assert!(!slot_state(&session, "outline.demote").enabled);
        assert!(!slot_state(&session, "outline.demoteToBody").enabled);
        session
            .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
            .unwrap();
        // Now ids[0] is Heading1; promoting again must reject at outermostLevel.
        assert!(!slot_state(&session, "outline.promote").enabled);
        let err = session
            .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
            .unwrap_err();
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);

        // Promoting Trailing Body (preceded by Heading2) promotes to Heading2.
        select(&mut session, ids[2]);
        session
            .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
            .unwrap();
        // Demoting Heading8 -> Heading9, then rejecting demote on Heading9.
        select(&mut session, ids[3]);
        session
            .execute_command(CommandRequest::new(cmd("outline.demote"), json!({})))
            .unwrap();
        assert!(!slot_state(&session, "outline.demote").enabled);
        select(&mut session, ids[4]);
        assert!(!slot_state(&session, "outline.demote").enabled);
        assert!(
            session
                .execute_command(CommandRequest::new(cmd("outline.demote"), json!({})))
                .is_err()
        );

        // Body paragraph single-block moveUp / moveDown works and tracks cursor.
        session
            .execute_command(CommandRequest::new(cmd("outline.demoteToBody"), json!({})))
            .unwrap();
        let noop_demote = session
            .execute_command(CommandRequest::new(cmd("outline.demoteToBody"), json!({})))
            .unwrap();
        assert!(!noop_demote.changed);

        session
            .execute_command(CommandRequest::new(cmd("outline.moveUp"), json!({})))
            .unwrap();
        let texts: Vec<String> = body_paras(&session)
            .into_iter()
            .map(|id| {
                let el = rocx_store::ops::find_element_in_part(session.package().main_part(), id)
                    .unwrap();
                project_final_paragraph_text(el)
            })
            .collect();
        assert_eq!(texts[3], "H9");
        assert_eq!(texts[4], "H8");

        // Header/Footer story rejects outline commands cleanly.
        let ftr_scope = StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        };
        let ftr_part = session
            .package()
            .part(&rocx_contracts::PartId::new("word/footer1.xml").unwrap())
            .unwrap();
        let ftr_p = ftr_part.root.children[0].as_element().unwrap().id;
        session
            .set_selection(DocumentSelection::collapsed(
                ftr_scope,
                CaretPosition {
                    part_id: rocx_contracts::PartId::new("word/footer1.xml").unwrap(),
                    paragraph_id: ftr_p,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        assert!(!slot_state(&session, "outline.promote").enabled);
        assert!(
            session
                .execute_command(CommandRequest::new(cmd("outline.promote"), json!({})))
                .is_err()
        );
    }
}
