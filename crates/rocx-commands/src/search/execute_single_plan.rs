use super::{
    ADDITIVE_RUN_PROPERTIES, BTreeMap, CaretPosition, CommandError, CommentMatchTarget,
    CommentReplaceBatch, CommentSpanEdit, DocumentSelection, EditorSession, FindMatch, FindOptions,
    InternalMatch, MarkupFilter, MarkupViewMode, MatchOutputMeta, NodeId, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, OoxmlProperty, OpenTypeFeatureSettings, ParagraphOffsetMap, PartId,
    ReplaceBatches, ReplaceFormatSpec, ReplacePlan, RunFormatSnapshot, RunReplaceTarget,
    SelectionMark, StoreRejection, StoryScope, StyleCascade, TrackedAuthoringEngine,
    TransactionOptions, TreeDocOp, TreePackageStore, VisibleParagraphMap,
    apply_paragraph_replace_format_to_plans, apply_run_replace_format, block_del_context_in_part,
    clamp_final_mark_in_store, extract_run_elem_d8_props, find_element_in_part, list_comments,
    read_rpr_opentype, read_rpr_variations, run_slices_in_range, scan_with_matcher,
    validate_comment_text_bounds, validate_story_replacement_text,
};

pub(super) fn scan_map_matches(
    target: &CommentMatchTarget<'_>,
    map: &VisibleParagraphMap,
    limit: usize,
    total_steps: &mut usize,
    out: &mut Vec<InternalMatch>,
) -> Result<bool, CommandError> {
    if !map.para_matches {
        return Ok(false);
    }
    let meta = MatchOutputMeta {
        story: &StoryScope::Body,
        part_id: target.part_id,
        paragraph_id: target.paragraph_id,
        comment_id: Some(target.comment_id),
        comment_author: Some(target.comment_author),
        replacement_template: target.ctx.replacement_template,
        match_mode: target.ctx.match_mode,
        whole_word: target.ctx.whole_word,
    };
    scan_with_matcher(
        &meta,
        map,
        target.ctx.matcher,
        target.ctx.format_filter,
        limit,
        total_steps,
        out,
    )
}

pub(super) fn plan_match_in_part(
    part: &OoxmlPart,
    m: &FindMatch,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    replacement: &str,
    replace_format: Option<&ReplaceFormatSpec>,
) -> Option<ReplacePlan> {
    let para = find_element_in_part(part, m.paragraph_id)?;
    let has_replace_fmt = replace_format.is_some_and(|f| !f.is_empty());
    let is_format_only = replacement.is_empty() && has_replace_fmt;
    let map = ParagraphOffsetMap::build_in_part(part, para, mode, filter);
    let final_ranges = map.proj_to_final_ranges(m.start_utf16, m.end_utf16);
    if let Some(&(first_start, _)) = final_ranges.first() {
        return Some(ReplacePlan {
            story: m.story.clone(),
            part_id: m.part_id.clone(),
            paragraph_id: m.paragraph_id,
            final_ranges,
            insert_offset: first_start,
            expanded_replacement: String::new(),
            is_format_only,
        });
    }
    if m.start_utf16 == m.end_utf16 {
        let block_ctx = block_del_context_in_part(part, m.paragraph_id, mode, filter);
        if !block_ctx.visible || block_ctx.allow_del_text {
            return None;
        }
        let has_para_fmt = replace_format.is_some_and(ReplaceFormatSpec::has_para_overrides);
        if is_format_only && has_para_fmt {
            return Some(ReplacePlan {
                story: m.story.clone(),
                part_id: m.part_id.clone(),
                paragraph_id: m.paragraph_id,
                final_ranges: Vec::new(),
                insert_offset: 0,
                expanded_replacement: String::new(),
                is_format_only: true,
            });
        }
        if !replacement.is_empty() {
            return Some(ReplacePlan {
                story: m.story.clone(),
                part_id: m.part_id.clone(),
                paragraph_id: m.paragraph_id,
                final_ranges: Vec::new(),
                insert_offset: map.proj_to_final_insert(m.start_utf16),
                expanded_replacement: String::new(),
                is_format_only: false,
            });
        }
    }
    None
}

pub(super) fn build_replace_batches(
    session: &EditorSession,
    matches: Vec<InternalMatch>,
    replacement_template: &str,
    replace_format: Option<&ReplaceFormatSpec>,
) -> Result<ReplaceBatches, CommandError> {
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut story_plans = Vec::new();
    let mut comment_order = Vec::new();
    let mut comment_map: BTreeMap<String, Vec<CommentSpanEdit>> = BTreeMap::new();

    for m in matches {
        if let Some(ref cid) = m.hit.comment_id {
            if replacement_template.is_empty() && replace_format.is_some_and(|f| !f.is_empty()) {
                continue;
            }
            validate_comment_text_bounds(&m.expanded_replacement)?;
            let entry = comment_map.entry(cid.clone()).or_insert_with(|| {
                comment_order.push(cid.clone());
                Vec::new()
            });
            entry.push(CommentSpanEdit {
                start_utf16: m.hit.start_utf16,
                end_utf16: m.hit.end_utf16,
                replacement: m.expanded_replacement,
            });
        } else if let Some(part) = session.package().part(&m.hit.part_id)
            && let Some(mut plan) = plan_match_in_part(
                part,
                &m.hit,
                mode,
                filter,
                replacement_template,
                replace_format,
            )
        {
            if !plan.is_format_only {
                validate_story_replacement_text(&m.expanded_replacement)?;
            }
            plan.expanded_replacement = m.expanded_replacement;
            story_plans.push(plan);
        }
    }

    let comment_batches = comment_order
        .into_iter()
        .filter_map(|cid| {
            comment_map.remove(&cid).map(|edits| CommentReplaceBatch {
                comment_id: cid,
                edits,
            })
        })
        .collect();
    Ok(ReplaceBatches {
        story_plans,
        comment_batches,
    })
}

pub(super) fn prepare_comment_updates(
    pkg: &OoxmlPackage,
    batches: &[CommentReplaceBatch],
) -> Result<Vec<(String, String)>, CommandError> {
    if batches.is_empty() {
        return Ok(Vec::new());
    }
    let comments = list_comments(pkg);
    let text_by_id: BTreeMap<String, String> =
        comments.into_iter().map(|c| (c.id, c.text)).collect();
    let mut updates = Vec::with_capacity(batches.len());
    for batch in batches {
        let orig = text_by_id
            .get(&batch.comment_id)
            .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
        let updated = apply_comment_edits_to_text(orig, &batch.edits)?;
        validate_comment_text_bounds(&updated)?;
        updates.push((batch.comment_id.clone(), updated));
    }
    Ok(updates)
}

pub(super) fn apply_comment_edits_to_text(
    orig: &str,
    edits: &[CommentSpanEdit],
) -> Result<String, CommandError> {
    let u16_to_byte = compute_utf16_to_byte_map(orig);
    let mut ordered = edits.to_vec();
    ordered.sort_by_key(|e| (e.start_utf16, e.end_utf16));
    let mut updated = orig.to_owned();
    for edit in ordered.iter().rev() {
        let bs = u16_to_byte
            .get(edit.start_utf16)
            .copied()
            .ok_or_else(|| CommandError::BadRequest("comment match start out of range".into()))?;
        let be = u16_to_byte
            .get(edit.end_utf16)
            .copied()
            .ok_or_else(|| CommandError::BadRequest("comment match end out of range".into()))?;
        updated.replace_range(bs..be, &edit.replacement);
    }
    Ok(updated)
}

pub(super) fn compute_utf16_to_byte_map(text: &str) -> Vec<usize> {
    let total_u16 = text.encode_utf16().count();
    let mut map = Vec::with_capacity(total_u16 + 1);
    for (byte_idx, ch) in text.char_indices() {
        for _ in 0..ch.len_utf16() {
            map.push(byte_idx);
        }
    }
    map.push(text.len());
    map
}

pub(super) fn execute_single_comment_replace(
    session: &mut EditorSession,
    matched: &InternalMatch,
) -> Result<Option<FindMatch>, CommandError> {
    let Some(ref cid) = matched.hit.comment_id else {
        return Ok(None);
    };
    let batch = [CommentReplaceBatch {
        comment_id: cid.clone(),
        edits: vec![CommentSpanEdit {
            start_utf16: matched.hit.start_utf16,
            end_utf16: matched.hit.end_utf16,
            replacement: matched.expanded_replacement.clone(),
        }],
    }];
    let updates = prepare_comment_updates(session.package(), &batch)?;
    let story = session.selection().story().clone();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story, selection_before, |store| {
        execute_comment_updates(store, &updates)?;
        Ok(((), selection_before))
    })?;
    session.set_active_comment_id(Some(cid.clone()));
    Ok(Some(matched.hit.clone()))
}

pub(super) fn execute_single_story_replace(
    session: &mut EditorSession,
    matched: &InternalMatch,
    replacement_template: &str,
    options: &FindOptions,
) -> Result<Option<FindMatch>, CommandError> {
    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();
    let Some(part) = session.package().part(&matched.hit.part_id) else {
        return Ok(None);
    };
    let Some(mut plan) = plan_match_in_part(
        part,
        &matched.hit,
        mode,
        &filter,
        replacement_template,
        options.replace_format.as_ref(),
    ) else {
        return Ok(None);
    };
    if !plan.is_format_only {
        validate_story_replacement_text(&matched.expanded_replacement)?;
    }
    plan.expanded_replacement = matched.expanded_replacement.clone();

    let next_final = if plan.is_format_only {
        plan.final_ranges
            .last()
            .map_or(plan.insert_offset, |&(_, fe)| fe)
    } else {
        plan.insert_offset
            .saturating_add(plan.expanded_replacement.encode_utf16().count())
    };
    let post_mark = SelectionMark {
        paragraph_id: matched.hit.paragraph_id,
        start: next_final,
        end: next_final,
    };
    let cascade = options
        .replace_format
        .as_ref()
        .filter(|f| f.has_run_overrides())
        .map(|_| session.style_cascade());
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let story = matched.hit.story.clone();
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        execute_story_replace_plans(
            store,
            &[plan],
            options.replace_format.as_ref(),
            cascade.as_deref(),
            tracked.as_ref(),
        )?;
        Ok(((), Some(post_mark)))
    })?;

    let next_caret =
        session.final_to_projected_offset(&matched.hit.story, matched.hit.paragraph_id, next_final);
    let _ = session.set_selection(DocumentSelection::collapsed(
        matched.hit.story.clone(),
        CaretPosition {
            part_id: matched.hit.part_id.clone(),
            paragraph_id: matched.hit.paragraph_id,
            utf16_offset: next_caret,
        },
    ));
    session.set_active_comment_id(None);
    Ok(Some(matched.hit.clone()))
}

pub(super) fn commit_replace_all_atomically(
    session: &mut EditorSession,
    story_plans: &[ReplacePlan],
    comment_updates: &[(String, String)],
    replace_format: Option<&ReplaceFormatSpec>,
) -> Result<(), CommandError> {
    let tracked = session.tracked_authoring_config_opt();
    let cascade = replace_format
        .filter(|f| f.has_run_overrides())
        .map(|_| session.style_cascade());
    let sel_story = session.selection().story().clone();
    let anchor = session.selection().anchor();
    let anchor_final = session.projected_to_final_caret(
        &sel_story,
        anchor.paragraph_id,
        usize::try_from(anchor.utf16_offset).unwrap_or(0),
    );
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(sel_story.clone(), selection_before, |store| {
        if !story_plans.is_empty() {
            execute_story_replace_plans(
                store,
                story_plans,
                replace_format,
                cascade.as_deref(),
                tracked.as_ref(),
            )?;
        }
        if !comment_updates.is_empty() {
            execute_comment_updates(store, comment_updates)?;
        }
        let anchor_mark =
            clamp_final_mark_in_store(store, &sel_story, anchor.paragraph_id, anchor_final);
        Ok(((), anchor_mark))
    })?;
    let story_now = session.selection().story().clone();
    let anchor_now = session.selection().anchor();
    let _ = session.set_selection(DocumentSelection::collapsed(story_now, anchor_now));
    Ok(())
}

pub(super) fn execute_comment_updates(
    store: &mut TreePackageStore,
    updates: &[(String, String)],
) -> Result<(), CommandError> {
    for (comment_id, text) in updates {
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::EditCommentText {
                comment_id: comment_id.clone(),
                text: text.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

pub(super) fn execute_story_replace_plans(
    store: &mut TreePackageStore,
    plans: &[ReplacePlan],
    replace_format: Option<&ReplaceFormatSpec>,
    cascade: Option<&StyleCascade>,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(fmt) = replace_format
        && fmt.has_para_overrides()
    {
        apply_paragraph_replace_format_to_plans(store, plans, fmt, tracked)?;
    }
    for plan in plans.iter().rev() {
        execute_single_plan_ops(store, plan, replace_format, cascade, tracked)?;
    }
    Ok(())
}

pub(super) fn run_rpr_element(run_elem: &OoxmlElement) -> Option<&OoxmlElement> {
    run_elem.children.iter().find_map(|c| {
        c.as_element()
            .filter(|e| e.is_wml("rPr"))
            .map(AsRef::as_ref)
    })
}

pub(super) fn snapshot_run_format_at_offset(
    store: &TreePackageStore,
    part_id: &PartId,
    paragraph_id: NodeId,
    offset: usize,
) -> Option<RunFormatSnapshot> {
    let part = store.package().part(part_id)?;
    let para = find_element_in_part(part, paragraph_id)?;
    let (_, _, run_elem) = run_slices_in_range(para, offset, offset + 1)
        .into_iter()
        .next()?;
    let rpr = run_rpr_element(run_elem);
    let mut props = extract_run_elem_d8_props(run_elem);
    if let Some(rpr_el) = rpr {
        for additive in ADDITIVE_RUN_PROPERTIES {
            if let Some(prop_el) = rpr_el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml(additive))
            {
                props.push(OoxmlProperty::with_attrs(
                    prop_el.local_name.as_ref(),
                    prop_el
                        .attributes
                        .iter()
                        .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
                ));
            }
        }
    }
    let opentype = rpr.map_or_else(OpenTypeFeatureSettings::default, read_rpr_opentype);
    let variations = rpr.map_or_else(Vec::new, read_rpr_variations);
    Some(RunFormatSnapshot {
        d8_and_additive: props,
        opentype,
        variations,
    })
}

pub(super) fn inserted_range_has_d8_or_typography(
    store: &TreePackageStore,
    part_id: &PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
) -> (bool, bool) {
    let Some(part) = store.package().part(part_id) else {
        return (false, false);
    };
    let Some(para) = find_element_in_part(part, paragraph_id) else {
        return (false, false);
    };
    let slices = run_slices_in_range(para, start, end);
    let has_d8 = slices
        .iter()
        .any(|(_, _, r)| !extract_run_elem_d8_props(r).is_empty());
    let has_typo = slices.iter().any(|(_, _, r)| {
        run_rpr_element(r).is_some_and(|rpr| {
            !read_rpr_opentype(rpr).is_default() || !read_rpr_variations(rpr).is_empty()
        })
    });
    (has_d8, has_typo)
}

pub(super) fn restore_run_format_snapshot(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    repl_u16: usize,
    snap: RunFormatSnapshot,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    let repl_end = plan.insert_offset + repl_u16;
    let (curr_has_d8, curr_has_typo) = inserted_range_has_d8_or_typography(
        store,
        &plan.part_id,
        plan.paragraph_id,
        plan.insert_offset,
        repl_end,
    );
    if !snap.d8_and_additive.is_empty() || curr_has_d8 {
        if let Some(cfg) = tracked {
            TrackedAuthoringEngine::set_run_properties(
                store,
                &plan.part_id,
                plan.paragraph_id,
                plan.insert_offset,
                repl_end,
                snap.d8_and_additive,
                cfg,
            )?;
        } else {
            store.transact_story(
                plan.story.clone(),
                [TreeDocOp::SetRunProperties {
                    paragraph_id: plan.paragraph_id,
                    start: plan.insert_offset,
                    end: repl_end,
                    properties: snap.d8_and_additive,
                }],
                TransactionOptions::interactive(),
            )?;
        }
    }
    if tracked.is_none()
        && (!snap.opentype.is_default() || !snap.variations.is_empty() || curr_has_typo)
    {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::SetRunTypography {
                paragraph_id: plan.paragraph_id,
                start: plan.insert_offset,
                end: repl_end,
                opentype: Some(snap.opentype),
                variations: Some(snap.variations),
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

pub(super) fn execute_single_plan_ops(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    replace_format: Option<&ReplaceFormatSpec>,
    cascade: Option<&StyleCascade>,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if plan.is_format_only {
        if let Some(fmt) = replace_format
            && fmt.has_run_overrides()
            && let Some(cas) = cascade
        {
            for &(fs, fe) in plan.final_ranges.iter().rev() {
                if fs < fe {
                    apply_run_replace_format(
                        store,
                        &RunReplaceTarget {
                            story: &plan.story,
                            part_id: &plan.part_id,
                            paragraph_id: plan.paragraph_id,
                            start: fs,
                            end: fe,
                        },
                        cas,
                        fmt,
                        tracked,
                    )?;
                }
            }
        }
        return Ok(());
    }

    let base_format_snapshot = if !plan.expanded_replacement.is_empty() {
        plan.final_ranges
            .iter()
            .copied()
            .find(|&(fs, fe)| fs < fe)
            .and_then(|(fs, _)| {
                snapshot_run_format_at_offset(store, &plan.part_id, plan.paragraph_id, fs)
            })
    } else {
        None
    };

    for &(fs, fe) in plan.final_ranges.iter().rev() {
        if fs < fe {
            delete_story_range(store, plan, fs, fe, tracked)?;
        }
    }
    if !plan.expanded_replacement.is_empty() {
        insert_story_text(store, plan, tracked)?;
        let repl_u16 = plan.expanded_replacement.encode_utf16().count();
        if repl_u16 > 0 {
            if let Some(snap) = base_format_snapshot {
                restore_run_format_snapshot(store, plan, repl_u16, snap, tracked)?;
            }
            if let Some(fmt) = replace_format
                && fmt.has_run_overrides()
                && let Some(cas) = cascade
            {
                apply_run_replace_format(
                    store,
                    &RunReplaceTarget {
                        story: &plan.story,
                        part_id: &plan.part_id,
                        paragraph_id: plan.paragraph_id,
                        start: plan.insert_offset,
                        end: plan.insert_offset + repl_u16,
                    },
                    cas,
                    fmt,
                    tracked,
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn delete_story_range(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    fs: usize,
    fe: usize,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::delete_range(store, &plan.part_id, plan.paragraph_id, fs, fe, cfg)?;
    } else {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::DeleteText {
                paragraph_id: plan.paragraph_id,
                start: fs,
                end: fe,
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

pub(super) fn insert_story_text(
    store: &mut TreePackageStore,
    plan: &ReplacePlan,
    tracked: Option<&rocx_review::TrackedAuthoringConfig>,
) -> Result<(), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::insert_text(
            store,
            &plan.part_id,
            plan.paragraph_id,
            plan.insert_offset,
            &plan.expanded_replacement,
            cfg,
        )?;
    } else {
        store.transact_story(
            plan.story.clone(),
            [TreeDocOp::InsertText {
                paragraph_id: plan.paragraph_id,
                offset: plan.insert_offset,
                text: plan.expanded_replacement.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}
