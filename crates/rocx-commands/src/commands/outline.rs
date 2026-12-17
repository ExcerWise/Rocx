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
mod tests;
