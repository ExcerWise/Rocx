use super::{
    BTreeSet, BlockDelContext, CommandError, EditorSession, FindFormatFilter, FindOptions,
    FindScope, HasFindMatch, InternalMatch, MAX_INLINE_DEPTH, MAX_WALK_DEPTH, MarkupFilter,
    MarkupViewMode, NodeId, NodeKind, OoxmlElement, OoxmlProperty, ParaFormatContext,
    ReplaceFormatSpec, ReplacePlan, ResolvedParagraphStyle, ResolvedRunStyle, RunReplaceTarget,
    SearchMatcher, SearchProjContext, SearchWalkState, SelectionMark, StoryScope, StyleCascade,
    TrackedAuthoringEngine, TransactionOptions, TreeDocOp, TreePackageStore, UnderlineStyle,
    VisibleParagraphMap, XmlNamespace, block_del_context_in_part, canonical_alignment_wml,
    collect_story_targets, compute_utf16_prefix_map, extract_paragraph_d8,
    extract_run_elem_d8_props, find_all_internal, find_element_in_part, is_search_suppressed_elem,
    list_comments, normalize_color_hex_or_auto, plan_match_in_part,
    project_paragraph_text_in_context, project_paragraph_text_in_part, remove_props,
    resolve_para_with_cascade, run_has_vanish, run_slices_in_range, scan_paragraph_matches,
    step_block_del_context, story_part_and_id, validate_highlight_token, walk_searchable_inline,
};

pub(super) fn apply_paragraph_replace_format_to_plans(
    store: &mut TreePackageStore,
    plans: &[ReplacePlan],
    fmt: &ReplaceFormatSpec,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let mut seen = BTreeSet::new();
    for plan in plans {
        if !seen.insert((plan.part_id.clone(), plan.paragraph_id)) {
            continue;
        }
        let Some(part) = store.package().part(&plan.part_id) else {
            continue;
        };
        let Some(para) = find_element_in_part(part, plan.paragraph_id) else {
            continue;
        };
        let mut props = extract_paragraph_d8(para);
        if let Some(ref p_style) = fmt.para_style_id {
            remove_props(&mut props, &["pStyle"]);
            props.push(OoxmlProperty::val("pStyle", p_style.as_str()));
        }
        if let Some(ref align) = fmt.alignment {
            let jc = canonical_alignment_wml(align)?;
            remove_props(&mut props, &["jc"]);
            props.push(OoxmlProperty::val("jc", jc));
        }
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_paragraph_properties(
                store,
                &plan.part_id,
                plan.paragraph_id,
                props,
                cfg,
            )?;
        } else {
            store.transact_story(
                plan.story.clone(),
                [TreeDocOp::SetParagraphProperties {
                    paragraph_id: plan.paragraph_id,
                    properties: props,
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    Ok(())
}

pub(super) fn apply_run_replace_format(
    store: &mut TreePackageStore,
    target: &RunReplaceTarget<'_>,
    cascade: &StyleCascade,
    fmt: &ReplaceFormatSpec,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let writes: Vec<(usize, usize, Vec<OoxmlProperty>)> = {
        let Some(part) = store.package().part(target.part_id) else {
            return Ok(());
        };
        let Some(para) = find_element_in_part(part, target.paragraph_id) else {
            return Ok(());
        };
        let p_resolved = resolve_para_with_cascade(cascade, para);
        let slices = run_slices_in_range(para, target.start, target.end);
        let mut out = Vec::with_capacity(slices.len().max(1));
        if slices.is_empty() {
            let mut props = Vec::new();
            apply_replace_format_on_props(
                &mut props,
                p_resolved.mark_run_style(),
                cascade,
                &p_resolved,
                fmt,
            )?;
            out.push((target.start, target.end, props));
        } else {
            for (cs, ce, run_elem) in slices {
                let mut props = extract_run_elem_d8_props(run_elem);
                let base_r_style = run_r_style_id(run_elem);
                let inherited =
                    cascade.resolve_run(&p_resolved.default_run_style, base_r_style, None);
                apply_replace_format_on_props(&mut props, &inherited, cascade, &p_resolved, fmt)?;
                out.push((cs, ce, props));
            }
        }
        out
    };
    for (cs, ce, props) in writes {
        if cs >= ce {
            continue;
        }
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                target.part_id,
                target.paragraph_id,
                cs,
                ce,
                props,
                cfg,
            )?;
        } else {
            store.transact_story(
                target.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: target.paragraph_id,
                    start: cs,
                    end: ce,
                    properties: props,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    Ok(())
}

pub(super) fn apply_replace_format_on_props(
    props: &mut Vec<OoxmlProperty>,
    base_inherited: &ResolvedRunStyle,
    cascade: &StyleCascade,
    p_resolved: &ResolvedParagraphStyle,
    fmt: &ReplaceFormatSpec,
) -> Result<(), CommandError> {
    let eff_inherited;
    let inherited = if let Some(ref c_style) = fmt.char_style_id {
        remove_props(props, &["rStyle"]);
        props.push(OoxmlProperty::val("rStyle", c_style.as_str()));
        eff_inherited =
            cascade.resolve_run(&p_resolved.default_run_style, Some(c_style.as_str()), None);
        &eff_inherited
    } else {
        base_inherited
    };
    if let Some(bold) = fmt.bold {
        remove_props(props, &["bCs"]);
        set_toggle_run_prop(props, "b", bold, inherited.is_bold());
    }
    if let Some(italic) = fmt.italic {
        remove_props(props, &["iCs"]);
        set_toggle_run_prop(props, "i", italic, inherited.is_italic());
    }
    if let Some(underline) = fmt.underline {
        let desired = if underline { "single" } else { "none" };
        remove_props(props, &["u"]);
        if underline || inherited.underline != UnderlineStyle::None {
            props.push(OoxmlProperty::val("u", desired));
        }
    }
    if let Some(strike) = fmt.strike {
        set_toggle_run_prop(props, "strike", strike, inherited.is_strike());
    }
    apply_replace_format_value_props(props, fmt)
}

pub(super) fn apply_replace_format_value_props(
    props: &mut Vec<OoxmlProperty>,
    fmt: &ReplaceFormatSpec,
) -> Result<(), CommandError> {
    if let Some(ref fam) = fmt.font_family {
        let trimmed = fam.trim();
        remove_props(props, &["rFonts"]);
        props.push(OoxmlProperty::with_attrs(
            "rFonts",
            [
                ("ascii", trimmed),
                ("hAnsi", trimmed),
                ("cs", trimmed),
                ("eastAsia", trimmed),
            ],
        ));
    }
    if let Some(pt) = fmt.font_size_pt {
        let hp = ((pt * 2.0).round() as u32).to_string();
        remove_props(props, &["sz", "szCs"]);
        props.push(OoxmlProperty::val("sz", hp.as_str()));
        props.push(OoxmlProperty::val("szCs", hp.as_str()));
    }
    if let Some(ref color) = fmt.color_hex {
        let norm = normalize_color_hex_or_auto(color)?;
        remove_props(props, &["color"]);
        props.push(OoxmlProperty::val("color", norm.as_str()));
    }
    if let Some(ref hl) = fmt.highlight {
        let token = validate_highlight_token(hl)?;
        remove_props(props, &["highlight"]);
        if token != "none" {
            props.push(OoxmlProperty::val("highlight", token));
        }
    }
    Ok(())
}

pub(super) fn set_toggle_run_prop(
    props: &mut Vec<OoxmlProperty>,
    name: &str,
    desired: bool,
    inherited: bool,
) {
    remove_props(props, &[name]);
    if desired {
        props.push(OoxmlProperty::flag(name));
    } else if inherited {
        props.push(OoxmlProperty::val(name, "0"));
    }
}

pub(super) fn clamp_final_mark_in_store(
    store: &TreePackageStore,
    story: &StoryScope,
    paragraph_id: NodeId,
    final_off: usize,
) -> Option<SelectionMark> {
    let story_store = store.open_story(story)?;
    let part = store.package().part(story_store.target_part_id())?;
    let para = find_element_in_part(part, paragraph_id)?;
    let len = project_paragraph_text_in_part(
        part,
        para,
        MarkupViewMode::NoMarkup,
        &MarkupFilter::default(),
    )
    .encode_utf16()
    .count();
    let clamped = final_off.min(len);
    Some(SelectionMark {
        paragraph_id,
        start: clamped,
        end: clamped,
    })
}

pub(super) fn is_comment_replaceable(replacement_template: &str, options: &FindOptions) -> bool {
    !(replacement_template.is_empty()
        && options
            .replace_format
            .as_ref()
            .is_some_and(|f| !f.is_empty()))
}

pub(super) fn find_active_comment_match(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let Some(active_cid) = session.active_comment_id() else {
        return Ok(None);
    };
    if !is_comment_replaceable(replacement_template, options) {
        return Ok(None);
    }
    let (all, _) = find_all_internal(session, pattern, Some(replacement_template), options)?;
    Ok(all
        .into_iter()
        .find(|m| m.hit.comment_id.as_deref() == Some(active_cid)))
}

pub(super) fn find_selected_or_next_match(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    if matches!(
        options.scope,
        FindScope::Comments | FindScope::DocumentAndComments
    ) && let Some(hit) =
        find_active_comment_match(session, pattern, replacement_template, options)?
    {
        return Ok(Some(hit));
    }
    if options.scope == FindScope::Comments {
        return find_next_replaceable(session, pattern, replacement_template, options);
    }

    let sel_story = session.selection().story().clone();
    let active_matches_scope = match options.scope {
        FindScope::ActiveStory => {
            let target_story = options.story.as_ref().unwrap_or(&sel_story);
            target_story == &sel_story
        }
        FindScope::AllStories | FindScope::DocumentAndComments => true,
        FindScope::Comments => false,
    };

    if active_matches_scope
        && !session.selection().is_caret_collapsed()
        && let Some(exact) =
            try_match_selected_span(session, &sel_story, pattern, replacement_template, options)?
    {
        return Ok(Some(exact));
    }
    find_next_replaceable(session, pattern, replacement_template, options)
}

pub(super) fn try_match_selected_span(
    session: &EditorSession,
    sel_story: &StoryScope,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let ordered = session.ordered_selection();
    if ordered.start.paragraph_id != ordered.end.paragraph_id {
        return Ok(None);
    }
    let s = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let e = usize::try_from(ordered.end.utf16_offset).unwrap_or(0);
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let Some((part_id, part)) = story_part_and_id(session.package(), sel_story) else {
        return Ok(None);
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return Ok(None);
    };
    let block_ctx = block_del_context_in_part(part, ordered.start.paragraph_id, mode, filter);
    if !block_ctx.visible {
        return Ok(None);
    }

    let matcher = SearchMatcher::compile(pattern, options)?;
    let cascade_opt = options
        .find_format
        .as_ref()
        .filter(|f| !f.is_empty())
        .map(|_| session.style_cascade());
    let format_filter = options.find_format.as_ref().filter(|f| !f.is_empty());
    let ctx = SearchProjContext {
        story: sel_story,
        part_id: &part_id,
        mode,
        filter,
        format_ctx: cascade_opt.as_ref().map(|c| ParaFormatContext {
            cascade: c,
            filter: format_filter,
        }),
        replacement_template: Some(replacement_template),
        match_mode: options.match_mode,
        whole_word: options.whole_word,
    };
    let mut hits = Vec::new();
    let mut steps = 0usize;
    let _ = scan_paragraph_matches(
        &ctx,
        para,
        block_ctx.allow_del_text,
        &matcher,
        1024,
        &mut steps,
        &mut hits,
    )?;
    Ok(hits.into_iter().find(|m| {
        m.hit.start_utf16 == s
            && m.hit.end_utf16 == e
            && plan_match_in_part(
                part,
                &m.hit,
                mode,
                filter,
                replacement_template,
                options.replace_format.as_ref(),
            )
            .is_some()
    }))
}

pub(super) fn find_next_replaceable(
    session: &EditorSession,
    pattern: &str,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<InternalMatch>, CommandError> {
    let (matches, _) = find_all_internal(session, pattern, Some(replacement_template), options)?;
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let is_replaceable = |m: &InternalMatch| {
        if m.hit.comment_id.is_some() {
            return is_comment_replaceable(replacement_template, options);
        }
        session
            .package()
            .part(&m.hit.part_id)
            .and_then(|part| {
                plan_match_in_part(
                    part,
                    &m.hit,
                    mode,
                    filter,
                    replacement_template,
                    options.replace_format.as_ref(),
                )
            })
            .is_some()
    };
    Ok(pick_next_match(session, options, matches, is_replaceable))
}

pub(super) fn pick_next_match<T, F>(
    session: &EditorSession,
    options: &FindOptions,
    matches: Vec<T>,
    mut is_eligible: F,
) -> Option<T>
where
    T: HasFindMatch,
    F: FnMut(&T) -> bool,
{
    if matches.is_empty() {
        return None;
    }
    if options.scope == FindScope::Comments
        || (options.scope == FindScope::DocumentAndComments
            && session.active_comment_id().is_some())
    {
        return pick_next_comment_match(session, options.wrap, matches, is_eligible);
    }
    let Ok(story_targets) = collect_story_targets(session, options) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let sel_story = session.selection().story();
    let Some(cursor_story_idx) = story_targets.iter().position(|(s, _)| s == sel_story) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let Some(cursor_part) = session.package().part(&story_targets[cursor_story_idx].1) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };

    let mut para_entries = Vec::new();
    collect_visible_story_paragraphs_for_mode(
        &cursor_part.root,
        0,
        BlockDelContext::default(),
        session.markup_mode(),
        session.markup_filter(),
        &mut para_entries,
    );
    let ordered = session.ordered_selection();
    let cursor_pos = if session.selection().is_caret_collapsed() {
        &ordered.start
    } else {
        &ordered.end
    };
    let cursor_ord = para_entries
        .iter()
        .position(|&(id, _)| id == cursor_pos.paragraph_id)
        .unwrap_or(0);
    let cursor_utf16 = usize::try_from(cursor_pos.utf16_offset).unwrap_or(0);
    let comment_story_idx = story_targets.len();

    let after_idx = matches.iter().position(|item| {
        let m = item.find_match();
        let m_story_idx = if m.comment_id.is_some() {
            comment_story_idx
        } else {
            story_targets
                .iter()
                .position(|(_, pid)| pid == &m.part_id)
                .unwrap_or(comment_story_idx)
        };
        let is_after = if m_story_idx > cursor_story_idx {
            true
        } else if m_story_idx < cursor_story_idx {
            false
        } else {
            let m_ord = para_entries
                .iter()
                .position(|&(id, _)| id == m.paragraph_id)
                .unwrap_or(0);
            m_ord > cursor_ord || (m_ord == cursor_ord && m.start_utf16 >= cursor_utf16)
        };
        is_after && is_eligible(item)
    });

    if let Some(idx) = after_idx {
        return matches.into_iter().nth(idx);
    }
    if options.wrap {
        return matches.into_iter().find(|m| is_eligible(m));
    }
    None
}

pub(super) fn pick_next_comment_match<T, F>(
    session: &EditorSession,
    wrap: bool,
    matches: Vec<T>,
    mut is_eligible: F,
) -> Option<T>
where
    T: HasFindMatch,
    F: FnMut(&T) -> bool,
{
    let Some(active_cid) = session.active_comment_id() else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let comment_ids: Vec<String> = list_comments(session.package())
        .into_iter()
        .map(|c| c.id)
        .collect();
    let Some(active_idx) = comment_ids.iter().position(|id| id == active_cid) else {
        return matches.into_iter().find(|m| is_eligible(m));
    };
    let after_idx = matches.iter().position(|item| {
        let Some(ref cid) = item.find_match().comment_id else {
            return false;
        };
        let m_idx = comment_ids.iter().position(|id| id == cid).unwrap_or(0);
        m_idx > active_idx && is_eligible(item)
    });
    if let Some(idx) = after_idx {
        return matches.into_iter().nth(idx);
    }
    if wrap {
        return matches.into_iter().find(|m| is_eligible(m));
    }
    None
}

pub(super) fn elem_is_ins_like(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
}

pub(super) fn elem_is_del_like(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom"))
}

pub(super) fn collect_visible_story_paragraphs_for_mode(
    elem: &OoxmlElement,
    depth: usize,
    block_ctx: BlockDelContext,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    out: &mut Vec<(NodeId, bool)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        if block_ctx.visible {
            out.push((elem.id, block_ctx.allow_del_text));
        }
        return;
    }
    if matches!(
        elem.kind,
        NodeKind::ParagraphProperties | NodeKind::RunProperties
    ) || elem.is_wml("sectPr")
    {
        return;
    }
    let next_ctx = step_block_del_context(elem, block_ctx, mode, filter);
    if !next_ctx.visible {
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_visible_story_paragraphs_for_mode(ce, depth + 1, next_ctx, mode, filter, out);
        }
    }
}

pub(super) fn paragraph_has_any_vanish(para: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_INLINE_DEPTH || is_search_suppressed_elem(para) || para.is_wml("txbxContent") {
        return false;
    }
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if (ce.kind == NodeKind::Run || (ce.kind == NodeKind::Generic && ce.is_wml("r")))
            && run_has_vanish(ce)
        {
            return true;
        }
        if paragraph_has_any_vanish(ce, depth + 1) {
            return true;
        }
    }
    false
}

pub(super) fn resolve_para_for_mode(
    cascade: &StyleCascade,
    para: &OoxmlElement,
    mode: MarkupViewMode,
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
    cascade.resolve_paragraph_for_markup_mode(p_style_id, ppr.map(|v| &**v), None, mode)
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

pub(super) fn effective_run_r_style_id(run: &OoxmlElement, mode: MarkupViewMode) -> Option<&str> {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))?;
    if mode == MarkupViewMode::Original
        && let Some(change) = rpr
            .children
            .iter()
            .rev()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rPrChange")))
    {
        return change
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
            .and_then(|inner| rpr_r_style_id(inner));
    }
    rpr_r_style_id(rpr)
}

pub(super) fn build_searchable_paragraph(
    para: &OoxmlElement,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    block_allow_del_text: bool,
    format_ctx: Option<&ParaFormatContext<'_>>,
    collect_format_spans: bool,
) -> VisibleParagraphMap {
    let para_resolved = format_ctx.map(|fc| resolve_para_for_mode(fc.cascade, para, mode));
    let para_matches = match (format_ctx.and_then(|fc| fc.filter), para_resolved.as_ref()) {
        (Some(fmt), Some(resolved)) => fmt.matches_paragraph(resolved),
        _ => true,
    };
    if !para_matches {
        return VisibleParagraphMap {
            projected_full: String::new(),
            searchable: String::new(),
            orig_byte_to_proj_u16: Vec::new(),
            has_vanish_or_synth: false,
            synth_sentinel_bytes: BTreeSet::new(),
            matching_byte_spans: Vec::new(),
            has_run_filter: collect_format_spans,
            para_matches: false,
        };
    }

    let projected_full = project_paragraph_text_in_context(
        para,
        mode,
        filter,
        BlockDelContext {
            visible: true,
            allow_del_text: block_allow_del_text,
        },
    );
    let orig_byte_to_proj_u16 = compute_utf16_prefix_map(&projected_full);
    let need_run_spans = collect_format_spans
        && format_ctx
            .and_then(|fc| fc.filter)
            .is_some_and(FindFormatFilter::has_run_criteria);
    let need_walk = need_run_spans || collect_format_spans || paragraph_has_any_vanish(para, 0);
    if !need_walk {
        return VisibleParagraphMap {
            searchable: projected_full.clone(),
            projected_full,
            orig_byte_to_proj_u16,
            has_vanish_or_synth: false,
            synth_sentinel_bytes: BTreeSet::new(),
            matching_byte_spans: Vec::new(),
            has_run_filter: false,
            para_matches: true,
        };
    }

    let mut searchable = String::with_capacity(projected_full.len());
    let mut mapped_u16 = vec![0usize; 1];
    let mut synth_sentinel_bytes = BTreeSet::new();
    let mut matching_byte_spans = Vec::new();
    let mut cursor_u16 = 0usize;
    let base_run_ok = match (format_ctx.and_then(|fc| fc.filter), para_resolved.as_ref()) {
        (Some(fmt), Some(resolved)) if fmt.has_run_criteria() => {
            fmt.matches_run(&resolved.default_run_style, None)
        }
        _ => true,
    };
    let mut state = SearchWalkState {
        mode,
        filter,
        searchable: &mut searchable,
        mapped_u16: &mut mapped_u16,
        synth_sentinel_bytes: &mut synth_sentinel_bytes,
        matching_byte_spans: &mut matching_byte_spans,
        cursor_u16: &mut cursor_u16,
        collect_spans: collect_format_spans,
        format_ctx,
        para_resolved: para_resolved.as_ref(),
    };
    walk_searchable_inline(
        &para.children,
        0,
        false,
        block_allow_del_text,
        base_run_ok,
        &mut state,
    );

    VisibleParagraphMap {
        projected_full,
        searchable,
        orig_byte_to_proj_u16: mapped_u16,
        has_vanish_or_synth: !synth_sentinel_bytes.is_empty(),
        synth_sentinel_bytes,
        matching_byte_spans,
        has_run_filter: need_run_spans,
        para_matches: true,
    }
}
