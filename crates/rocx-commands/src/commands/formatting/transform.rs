use super::{
    ACCEPTED_PARAGRAPH_PROPERTIES, Arc, CommandError, EditorSession, NodeId, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlProperty, OrderedSelection, ResolvedParagraphStyle,
    ResolvedRunStyle, RunFormatWrite, RunPropTarget, StoreRejection, StoryScope, StyleCascade,
    TrackedAuthoringEngine, TransactionOptions, TreeDocOp, UnderlineStyle, VerticalAlign,
    XmlNamespace, collect_story_paragraphs, extract_d8_from_rpr, find_element_in_part,
    project_final_paragraph_text, story_part, u32_to_usize,
};

pub(crate) fn build_cascade(session: &EditorSession) -> Arc<StyleCascade> {
    session.style_cascade()
}

pub(crate) fn resolve_para_with_cascade(
    cascade: &StyleCascade,
    para: &OoxmlElement,
) -> ResolvedParagraphStyle {
    let ppr = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")));
    let p_style_id = ppr.and_then(|p| {
        p.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    cascade.resolve_paragraph(p_style_id, ppr.map(|v| &**v), None)
}

pub(super) fn rpr_r_style_id(rpr: &OoxmlElement) -> Option<&str> {
    rpr.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rStyle")))
        .and_then(|e| e.wml_attr("val"))
}

pub(super) fn run_r_style_id(run: &OoxmlElement) -> Option<&str> {
    run.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .and_then(|r| rpr_r_style_id(r))
}

pub(super) fn para_mark_r_style_id(para: &OoxmlElement) -> Option<&str> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        })
        .and_then(|r| rpr_r_style_id(r))
}

pub(super) fn resolve_run_with_cascade(
    cascade: &StyleCascade,
    para_resolved: &ResolvedParagraphStyle,
    run: &OoxmlElement,
) -> ResolvedRunStyle {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")));
    let r_style_id = run_r_style_id(run);
    cascade.resolve_run(
        &para_resolved.default_run_style,
        r_style_id,
        rpr.map(|v| &**v),
    )
}

pub(super) fn resolve_run_inherited_with_cascade(
    cascade: &StyleCascade,
    para_resolved: &ResolvedParagraphStyle,
    run: &OoxmlElement,
) -> ResolvedRunStyle {
    cascade.resolve_run(&para_resolved.default_run_style, run_r_style_id(run), None)
}

pub(super) fn collapsed_r_style_id<'a>(
    props: &'a [OoxmlProperty],
    para: &'a OoxmlElement,
    final_off: usize,
) -> Option<&'a str> {
    if let Some(rstyle) = props.iter().find(|p| p.local_name == "rStyle") {
        return rstyle.attributes.get("val").map(String::as_str);
    }
    run_elem_at_offset(para, final_off)
        .and_then(run_r_style_id)
        .or_else(|| para_mark_r_style_id(para))
}

pub(super) fn is_run_target_active(session: &EditorSession, target: RunPropTarget) -> bool {
    let story = session.selection().story();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), story) else {
        return is_collapsed
            && session
                .pending_run_props()
                .is_some_and(|p| pending_prop_active(p, target));
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return is_collapsed
            && session
                .pending_run_props()
                .is_some_and(|p| pending_prop_active(p, target));
    };
    let cascade = build_cascade(session);
    let para_resolved = resolve_para_with_cascade(&cascade, para);
    if is_collapsed {
        let final_off = session.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        if let Some(pending) = session.pending_run_props() {
            let r_style_id = collapsed_r_style_id(pending, para, final_off);
            let resolved = cascade.resolve_run_with_props(
                &para_resolved.default_run_style,
                r_style_id,
                pending,
            );
            return resolved_run_target_active(&resolved, target);
        }
        let resolved = run_elem_at_offset(para, final_off)
            .map(|r| resolve_run_with_cascade(&cascade, &para_resolved, r))
            .unwrap_or_else(|| para_resolved.mark_run_style().clone());
        return resolved_run_target_active(&resolved, target);
    }
    let ranges = selected_run_ranges(session, story, &ordered).unwrap_or_default();
    let mut all_runs = Vec::new();
    for (pid, s, e) in ranges {
        if let Some(p) = find_element_in_part(part, pid) {
            all_runs.extend(overlapping_run_elements(p, s, e));
        }
    }
    if all_runs.is_empty() {
        return resolved_run_target_active(para_resolved.mark_run_style(), target);
    }
    all_runs.into_iter().all(|r| {
        resolved_run_target_active(
            &resolve_run_with_cascade(&cascade, &para_resolved, r),
            target,
        )
    })
}

pub(super) fn resolved_run_target_active(style: &ResolvedRunStyle, target: RunPropTarget) -> bool {
    match target {
        RunPropTarget::Bold => style.is_bold(),
        RunPropTarget::Italic => style.is_italic(),
        RunPropTarget::Underline => style.underline != UnderlineStyle::None,
        RunPropTarget::Strike => style.is_strike(),
        RunPropTarget::DoubleStrike => style.is_double_strike(),
        RunPropTarget::Caps => style.is_caps(),
        RunPropTarget::SmallCaps => style.is_small_caps(),
        RunPropTarget::Subscript => style.vertical_align == VerticalAlign::Subscript,
        RunPropTarget::Superscript => style.vertical_align == VerticalAlign::Superscript,
    }
}

pub(super) fn pending_prop_active(props: &[OoxmlProperty], target: RunPropTarget) -> bool {
    match target {
        RunPropTarget::Bold => prop_bool_active(props, "b"),
        RunPropTarget::Italic => prop_bool_active(props, "i"),
        RunPropTarget::Underline => props
            .iter()
            .find(|p| p.local_name == "u")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v != "none")),
        RunPropTarget::Strike => prop_bool_active(props, "strike"),
        RunPropTarget::DoubleStrike => prop_bool_active(props, "dstrike"),
        RunPropTarget::Caps => prop_bool_active(props, "caps"),
        RunPropTarget::SmallCaps => prop_bool_active(props, "smallCaps"),
        RunPropTarget::Subscript => props
            .iter()
            .find(|p| p.local_name == "vertAlign")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v == "subscript")),
        RunPropTarget::Superscript => props
            .iter()
            .find(|p| p.local_name == "vertAlign")
            .is_some_and(|p| p.attributes.get("val").is_some_and(|v| v == "superscript")),
    }
}

pub(super) fn prop_bool_active(props: &[OoxmlProperty], name: &str) -> bool {
    props
        .iter()
        .find(|p| p.local_name == name)
        .is_some_and(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
}

pub(super) fn apply_run_transform<F>(
    session: &mut EditorSession,
    mut transform: F,
) -> Result<(), CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>, &ResolvedRunStyle),
{
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let cascade = build_cascade(session);
    let tracked = session.tracked_authoring_config_opt();

    if is_collapsed {
        let final_off = session.projected_to_final_caret(
            &story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        let (para_empty, inherited, mut next_props) = {
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, ordered.start.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
            let p_resolved = resolve_para_with_cascade(&cascade, para);
            let base_props = session
                .pending_run_props()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| extract_run_d8_props_at_offset(para, final_off));
            let r_style_id = collapsed_r_style_id(&base_props, para, final_off);
            let inherited = cascade.resolve_run(&p_resolved.default_run_style, r_style_id, None);
            (
                project_final_paragraph_text(para).is_empty(),
                inherited,
                base_props,
            )
        };
        transform(&mut next_props, &inherited);
        session.set_pending_run_props(Some(next_props.clone()));
        if para_empty && tracked.is_none() {
            session.transact_story(
                story,
                [TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: ordered.start.paragraph_id,
                    properties: next_props,
                }],
                TransactionOptions::interactive(),
            )?;
        }
        return Ok(());
    }

    let writes = build_multi_run_writes(session, &story, &ordered, &cascade, &mut transform)?;
    if !writes.is_empty() {
        if let Some(cfg) = tracked {
            let part_id = ordered.start.part_id.clone();
            let sel_mark = Some(session.final_selection_mark());
            session.with_atomic_package_undo(story, sel_mark, |store| {
                for w in writes {
                    TrackedAuthoringEngine::set_run_properties(
                        store,
                        &part_id,
                        w.paragraph_id,
                        w.start,
                        w.end,
                        w.properties,
                        &cfg,
                    )?;
                }
                Ok(((), sel_mark))
            })?;
        } else {
            let ops: Vec<TreeDocOp> = writes
                .into_iter()
                .map(|w| TreeDocOp::SetRunProperties {
                    paragraph_id: w.paragraph_id,
                    start: w.start,
                    end: w.end,
                    properties: w.properties,
                })
                .collect();
            session.transact_story(story, ops, TransactionOptions::interactive())?;
        }
    }
    session.set_pending_run_props(None);
    Ok(())
}

pub(super) fn build_multi_run_writes<F>(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
    cascade: &StyleCascade,
    transform: &mut F,
) -> Result<Vec<RunFormatWrite>, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>, &ResolvedRunStyle),
{
    let ranges = selected_run_ranges(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut writes = Vec::new();
    for (pid, range_s, range_e) in ranges {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let p_resolved = resolve_para_with_cascade(cascade, para);
        let slices = run_slices_in_range(para, range_s, range_e);
        if slices.is_empty() {
            let mut next = Vec::new();
            transform(&mut next, p_resolved.mark_run_style());
            writes.push(RunFormatWrite {
                paragraph_id: pid,
                start: range_s,
                end: range_e,
                properties: next,
            });
            continue;
        }
        for (s, e, run_elem) in slices {
            let inherited = resolve_run_inherited_with_cascade(cascade, &p_resolved, run_elem);
            let mut props = extract_run_elem_d8_props(run_elem);
            transform(&mut props, &inherited);
            writes.push(RunFormatWrite {
                paragraph_id: pid,
                start: s,
                end: e,
                properties: props,
            });
        }
    }
    Ok(writes)
}

pub(crate) fn apply_paragraph_transform<F>(
    session: &mut EditorSession,
    transform: F,
) -> Result<(), CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    apply_paragraph_transform_with_line_numbers(session, None, transform).map(|_| ())
}

pub(super) fn apply_paragraph_transform_with_line_numbers<F>(
    session: &mut EditorSession,
    suppress_line_numbers: Option<bool>,
    transform: F,
) -> Result<bool, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    apply_paragraph_transform_with_overrides(session, suppress_line_numbers, None, transform)
}

pub(super) fn apply_paragraph_transform_with_overrides<F>(
    session: &mut EditorSession,
    suppress_line_numbers: Option<bool>,
    suppress_auto_hyphens: Option<bool>,
    mut transform: F,
) -> Result<bool, CommandError>
where
    F: FnMut(&mut Vec<OoxmlProperty>),
{
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let para_ids = selected_paragraphs(session, &story, &ordered)?;
    let tracked = session.tracked_authoring_config_opt();
    if tracked.is_some() && suppress_auto_hyphens.is_some() {
        return Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported,
        ));
    }
    let writes: Vec<(NodeId, Vec<OoxmlProperty>)> = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let mut out = Vec::with_capacity(para_ids.len());
        for pid in para_ids {
            let Some(para) = find_element_in_part(part, pid) else {
                continue;
            };
            let mut props = extract_paragraph_d8(para);
            transform(&mut props);
            out.push((pid, props));
        }
        out
    };
    if writes.is_empty() {
        return Ok(false);
    }
    if let Some(cfg) = tracked {
        let part_id = ordered.start.part_id.clone();
        let sel_mark = Some(session.final_selection_mark());
        session.with_atomic_package_undo(story, sel_mark, |store| {
            for (pid, props) in writes {
                TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
                    store,
                    &part_id,
                    pid,
                    props,
                    suppress_line_numbers,
                    &cfg,
                )?;
            }
            Ok(((), sel_mark))
        })?;
    } else {
        let ops: Vec<TreeDocOp> = writes
            .into_iter()
            .map(
                |(paragraph_id, properties)| TreeDocOp::SetParagraphProperties {
                    paragraph_id,
                    properties,
                    suppress_line_numbers,
                    suppress_auto_hyphens,
                },
            )
            .collect();
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    Ok(true)
}

pub(crate) fn selected_paragraphs(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<Vec<NodeId>, CommandError> {
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let all = collect_story_paragraphs(part);
    let Some(start_idx) = all.iter().position(|&id| id == ordered.start.paragraph_id) else {
        return Ok(vec![ordered.start.paragraph_id]);
    };
    let end_idx = all
        .iter()
        .position(|&id| id == ordered.end.paragraph_id)
        .unwrap_or(start_idx);
    let (lo, hi) = if start_idx <= end_idx {
        (start_idx, end_idx)
    } else {
        (end_idx, start_idx)
    };
    Ok(all[lo..=hi].to_vec())
}

pub(crate) fn selected_run_ranges(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<Vec<(NodeId, usize, usize)>, CommandError> {
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        let s = u32_to_usize(ordered.start.utf16_offset);
        let e = u32_to_usize(ordered.end.utf16_offset);
        return Ok(session
            .projected_to_final_ranges(story, ordered.start.paragraph_id, s, e)
            .into_iter()
            .map(|(fs, fe)| (ordered.start.paragraph_id, fs, fe))
            .collect());
    }
    let pids = selected_paragraphs(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut ranges = Vec::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        if idx == 0 {
            let proj_len = session.project_paragraph_text(para).encode_utf16().count();
            let s = u32_to_usize(ordered.start.utf16_offset);
            for (fs, fe) in session.projected_to_final_ranges(story, pid, s, proj_len) {
                ranges.push((pid, fs, fe));
            }
        } else if idx + 1 == pids.len() {
            let e = u32_to_usize(ordered.end.utf16_offset);
            for (fs, fe) in session.projected_to_final_ranges(story, pid, 0, e) {
                ranges.push((pid, fs, fe));
            }
        } else {
            let final_len = project_final_paragraph_text(para).encode_utf16().count();
            if final_len > 0 {
                ranges.push((pid, 0, final_len));
            }
        }
    }
    Ok(ranges)
}

pub(crate) fn extract_run_d8_props_at_offset(
    para: &OoxmlElement,
    offset: usize,
) -> Vec<OoxmlProperty> {
    if let Some(run) = run_elem_at_offset(para, offset) {
        return extract_run_elem_d8_props(run);
    }
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        })
        .map(|el| extract_d8_from_rpr(el))
        .unwrap_or_default()
}

pub(crate) fn extract_run_elem_d8_props(run: &OoxmlElement) -> Vec<OoxmlProperty> {
    run.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .map(|el| extract_d8_from_rpr(el))
        .unwrap_or_default()
}

pub(crate) fn extract_paragraph_d8(para: &OoxmlElement) -> Vec<OoxmlProperty> {
    let Some(ppr) = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
    else {
        return Vec::new();
    };
    ppr.children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.namespace != XmlNamespace::Wml
                || !ACCEPTED_PARAGRAPH_PROPERTIES.contains(&elem.local_name.as_ref())
            {
                return None;
            }
            Some(OoxmlProperty::with_attrs(
                elem.local_name.as_ref(),
                elem.attributes
                    .iter()
                    .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
            ))
        })
        .collect()
}

pub(crate) fn remove_props(props: &mut Vec<OoxmlProperty>, names: &[&str]) {
    props.retain(|p| !names.contains(&p.local_name.as_str()));
}

pub(crate) fn run_elem_at_offset(para: &OoxmlElement, offset: usize) -> Option<&OoxmlElement> {
    let slices = collect_paragraph_runs_utf16(para);
    if let Some((_, _, run)) = slices.iter().find(|(s, e, _)| offset >= *s && offset < *e) {
        return Some(*run);
    }
    slices
        .iter()
        .rfind(|(s, e, _)| offset >= *s && offset <= *e)
        .or_else(|| slices.last())
        .map(|(_, _, run)| *run)
}

pub(crate) fn overlapping_run_elements(
    para: &OoxmlElement,
    start: usize,
    end: usize,
) -> Vec<&OoxmlElement> {
    collect_paragraph_runs_utf16(para)
        .into_iter()
        .filter(|(s, e, _)| *s < end && *e > start)
        .map(|(_, _, r)| r)
        .collect()
}

pub(crate) fn run_slices_in_range(
    para: &OoxmlElement,
    start: usize,
    end: usize,
) -> Vec<(usize, usize, &OoxmlElement)> {
    collect_paragraph_runs_utf16(para)
        .into_iter()
        .filter_map(|(s, e, run)| {
            let cs = s.max(start);
            let ce = e.min(end);
            (cs < ce).then_some((cs, ce, run))
        })
        .collect()
}

pub(super) fn collect_paragraph_runs_utf16(
    para: &OoxmlElement,
) -> Vec<(usize, usize, &OoxmlElement)> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    walk_inline_runs(&para.children, &mut cursor, &mut out);
    out
}

pub(super) fn walk_inline_runs<'a>(
    nodes: &'a [OoxmlNode],
    cursor: &mut usize,
    out: &mut Vec<(usize, usize, &'a OoxmlElement)>,
) {
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_run_like(elem) {
            let s = *cursor;
            let len = run_final_utf16_len(elem);
            *cursor += len;
            out.push((s, *cursor, elem));
        } else if is_unit_atom_elem(elem) {
            *cursor += 1;
        } else if !is_skipped_inline_container(elem) {
            walk_inline_runs(&elem.children, cursor, out);
        }
    }
}

pub(super) fn is_run_like(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

pub(super) fn is_skipped_inline_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties
            | NodeKind::ParagraphProperties
            | NodeKind::ContentControlProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr"
                    | "rPr"
                    | "sdtPr"
                    | "sdtEndPr"
                    | "del"
                    | "moveFrom"
                    | "delText"
                    | "delInstrText"
                    | "instrText"
                    | "fldChar"
                    | "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "proofErr"
            ))
}

pub(super) fn is_unit_atom_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
            | NodeKind::Ruby
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "tab"
                | "br"
                | "cr"
                | "drawing"
                | "object"
                | "footnoteReference"
                | "endnoteReference"
                | "noBreakHyphen"
                | "softHyphen"
                | "sym"
                | "ruby"
        ))
}

pub(super) fn run_final_utf16_len(run: &OoxmlElement) -> usize {
    fn walk_run(elem: &OoxmlElement, depth: usize) -> usize {
        if depth > 32 || is_skipped_inline_container(elem) {
            return 0;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            return elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .map(|t| t.value.encode_utf16().count())
                .sum();
        }
        if is_unit_atom_elem(elem) {
            return 1;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| walk_run(c, depth + 1))
            .sum()
    }
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|c| walk_run(c, 0))
        .sum()
}

pub(crate) fn extract_paragraph_num_pr(para: &OoxmlElement) -> Option<(String, u8)> {
    let ppr = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))?;
    let num_pr = ppr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("numPr")))?;
    let num_id = num_pr
        .children
        .iter()
        .find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("numId"))
                .and_then(|e| e.wml_attr("val"))
        })?
        .to_owned();
    if num_id == "0" {
        return None;
    }
    let ilvl = num_pr
        .children
        .iter()
        .find_map(|c| {
            c.as_element()
                .filter(|e| e.is_wml("ilvl"))
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
        })
        .unwrap_or(0);
    Some((num_id, ilvl.min(8)))
}
