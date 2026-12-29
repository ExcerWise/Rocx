use super::{
    CaretPosition, CommandError, DocumentSelection, EditorSession, MarkupFilter, MarkupViewMode,
    NodeId, OoxmlProperty, OrderedSelection, ParagraphOffsetMap, SelectionMark, StoreRejection,
    StoryScope, TrackedAuthoringEngine, TrackedDeleteView, TransactionOptions, TreeDocOp,
    TreePackageStore, Value, adjacent_sibling_paragraph, check_selection_editable,
    delete_non_collapsed_in_store, enabled_state, ensure_selection_editable, find_created_in_store,
    find_element_in_part, find_paragraph_after_in_store, get_style, json, localized_disabled,
    next_boundary_utf16, obj_or_empty, opt_bool, opt_str, parse_delete_unit_word,
    prev_boundary_utf16, project_final_paragraph_text, req_str, story_part, u32_to_usize,
};

pub(super) fn can_edit_selection(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

pub(super) fn can_select_all(session: &EditorSession) -> super::super::CanExecuteState {
    let story = session.selection().story().clone();
    if session.story_has_any_paragraph(&story) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

pub(super) fn can_undo(session: &EditorSession) -> super::super::CanExecuteState {
    if session.store().can_undo() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.nothingToUndo")
    }
}

pub(super) fn can_redo(session: &EditorSession) -> super::super::CanExecuteState {
    if session.store().can_redo() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.nothingToRedo")
    }
}

pub(super) fn can_format_painter_toggle(session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(session.format_painter().active)
}

pub(super) fn can_format_painter_apply(session: &EditorSession) -> super::super::CanExecuteState {
    if !session.format_painter().active {
        return localized_disabled(session, "disabledReason.noCopiedFormatting");
    }
    can_edit_selection(session)
}

pub(super) fn can_ime_active(session: &EditorSession) -> super::super::CanExecuteState {
    if session.ime().active().is_some() {
        enabled_state(true)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

pub(super) fn merge_pending_run_props(
    pending: Option<&[OoxmlProperty]>,
    extra: Option<OoxmlProperty>,
) -> Option<Vec<OoxmlProperty>> {
    match (pending, extra) {
        (None, None) => None,
        (Some(p), None) => Some(p.to_vec()),
        (None, Some(e)) => Some(vec![e]),
        (Some(p), Some(e)) => {
            let mut merged: Vec<OoxmlProperty> = p
                .iter()
                .filter(|prop| prop.local_name != e.local_name)
                .cloned()
                .collect();
            merged.push(e);
            Some(merged)
        }
    }
}

pub(super) fn resolve_insert_run_props(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &OrderedSelection,
    text_utf16: usize,
    extra_rpr: Option<OoxmlProperty>,
) -> Result<Option<Vec<OoxmlProperty>>, CommandError> {
    if text_utf16 == 0 {
        return Ok(None);
    }
    if let Some(pending) = session.pending_run_props() {
        return Ok(merge_pending_run_props(Some(pending), extra_rpr));
    }
    let Some(extra) = extra_rpr else {
        return Ok(None);
    };
    let start_final = session.projected_to_final_caret(
        story,
        ordered.start.paragraph_id,
        u32_to_usize(ordered.start.utf16_offset),
    );
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, ordered.start.paragraph_id)
        .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
    let base = super::super::formatting::extract_run_d8_props_at_offset(para, start_final);
    Ok(merge_pending_run_props(Some(&base), Some(extra)))
}

/// Compute the actual inserted text before calculating caret and undo offsets.
pub(crate) fn postal_insertion(session: &EditorSession, text: &str) -> Option<String> {
    use rocx_store::{inline_sdt_at_utf16, inline_sdt_start_utf16, parse_sdt_form_props};
    if text.is_empty() || text.len() > 32 || !text.is_ascii() {
        return None;
    }
    let story = session.selection().story();
    let index = session.store().body().index();
    if matches!(story, StoryScope::Body) && index.content_controls().is_empty() {
        return None;
    }
    let ordered = session.ordered_selection();
    let start = &ordered.start;
    if start.paragraph_id != ordered.end.paragraph_id {
        return None;
    }
    let para = session.find_part_element(&start.part_id, start.paragraph_id)?;
    let offset = session.projected_to_final_caret(
        story,
        start.paragraph_id,
        u32_to_usize(start.utf16_offset),
    );
    let (id, base) = if let Some(id) = inline_sdt_at_utf16(para, offset) {
        (id, inline_sdt_start_utf16(para, id)?)
    } else if matches!(story, StoryScope::Body) {
        let mut id = start.paragraph_id;
        loop {
            id = index.parent_of(id)?;
            if index.content_controls().contains(&id) {
                break (id, 0);
            }
        }
    } else {
        (super::super::structure::active_sdt_id(session)?, 0)
    };
    let control = session.find_part_element(&start.part_id, id)?;
    let Some(rocx_contracts::FormValidationRule::PostalCode(country)) =
        parse_sdt_form_props(control).validation
    else {
        return None;
    };
    let pos = offset.checked_sub(base)?;
    if pos > 8 {
        return None;
    }
    let end = session.projected_to_final_caret(
        story,
        start.paragraph_id,
        u32_to_usize(ordered.end.utf16_offset),
    );
    let current = project_final_paragraph_text(para);
    let mut units = current.encode_utf16().skip(base);
    let before = String::from_utf16(&units.by_ref().take(pos).collect::<Vec<_>>()).ok()?;
    let next = units
        .nth(end.checked_sub(offset)?)
        .and_then(|u| char::from_u32(u.into()));
    Some(country.format_insert(&before, text, next))
}

pub(super) fn insert_text_with_optional_props(
    session: &mut EditorSession,
    text: &str,
    replace_selection: bool,
    extra_rpr: Option<OoxmlProperty>,
) -> Result<(bool, u32), CommandError> {
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();

    if text.is_empty() && (is_collapsed || !replace_selection) {
        ensure_selection_editable(session)?;
        return Ok((false, ordered.start.utf16_offset));
    }

    let formatted = postal_insertion(session, text);
    let text = formatted.as_deref().unwrap_or(text);
    let text_utf16 = text.encode_utf16().count();
    let pending = resolve_insert_run_props(session, &story, &ordered, text_utf16, extra_rpr)?;
    let (pending_opentype, pending_variations) = if text_utf16 > 0 {
        (
            session.pending_run_opentype().cloned(),
            session.pending_run_variations().map(ToOwned::to_owned),
        )
    } else {
        (None, None)
    };
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();
    let part_id = ordered.start.part_id.clone();
    let collapsed_insert_off = if is_collapsed || !replace_selection {
        Some(session.projected_to_final_caret(
            &story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        ))
    } else {
        None
    };

    let (target_para, next_final_off) =
        session.with_atomic_package_undo(story.clone(), selection_before, |store| {
            let (para_id, insert_off) = if let Some(f) = collapsed_insert_off {
                (ordered.start.paragraph_id, f)
            } else {
                delete_non_collapsed_in_store(
                    store,
                    &story,
                    &ordered,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: tracked.as_ref(),
                    },
                )?
            };

            if !text.is_empty() {
                if let Some(cfg) = tracked.as_ref() {
                    TrackedAuthoringEngine::insert_text(
                        store, &part_id, para_id, insert_off, text, cfg,
                    )?;
                } else {
                    store.transact_story(
                        story.clone(),
                        [TreeDocOp::InsertText {
                            paragraph_id: para_id,
                            offset: insert_off,
                            text: text.to_owned(),
                        }],
                        TransactionOptions::with_history(false),
                    )?;
                }
            }
            if let Some(props) = pending {
                let end = insert_off + text_utf16;
                if let Some(cfg) = tracked.as_ref() {
                    TrackedAuthoringEngine::set_run_properties(
                        store, &part_id, para_id, insert_off, end, props, cfg,
                    )?;
                } else {
                    store.transact_story(
                        story.clone(),
                        [TreeDocOp::SetRunProperties {
                            paragraph_id: para_id,
                            start: insert_off,
                            end,
                            properties: props,
                        }],
                        TransactionOptions::with_history(false),
                    )?;
                }
            }
            if text_utf16 > 0
                && tracked.is_none()
                && (pending_opentype.is_some() || pending_variations.is_some())
            {
                let end = insert_off + text_utf16;
                store.transact_story(
                    story.clone(),
                    [TreeDocOp::SetRunTypography {
                        paragraph_id: para_id,
                        start: insert_off,
                        end,
                        opentype: pending_opentype,
                        variations: pending_variations,
                        char_scale_pct: None,
                        kerning_min_half_pt: None,
                    }],
                    TransactionOptions::with_history(false),
                )?;
            }

            let next_final = insert_off + text_utf16;
            let mark = SelectionMark {
                paragraph_id: para_id,
                start: next_final,
                end: next_final,
            };
            Ok(((para_id, next_final), Some(mark)))
        })?;

    session.set_pending_run_props(None);
    let next_proj = session.final_to_projected_offset(&story, target_para, next_final_off);
    session.set_selection(DocumentSelection::collapsed(
        story,
        CaretPosition {
            part_id,
            paragraph_id: target_para,
            utf16_offset: next_proj,
        },
    ))?;
    Ok((true, next_proj))
}

pub(super) fn exec_insert_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let text = req_str(map, "text")?;
    let replace_selection = opt_bool(map, "replaceSelection")?.unwrap_or(true);
    let ime_active = session.ime().active().is_some();
    let should_check_ordinal =
        !ime_active && is_single_ordinal_trigger(text) && postal_insertion(session, text).is_none();
    let (changed, next_proj) =
        insert_text_with_optional_props(session, text, replace_selection, None)?;
    if !changed {
        return Ok((false, json!({})));
    }
    if should_check_ordinal {
        let story = session.selection().story().clone();
        let caret = session.selection().focus();
        let after_final = session.projected_to_final_caret(
            &story,
            caret.paragraph_id,
            u32_to_usize(caret.utf16_offset),
        );
        let trigger_len = text.encode_utf16().count();
        if let Some(token_end_final) = after_final.checked_sub(trigger_len) {
            try_auto_superscript_preceding_ordinal(session, caret.paragraph_id, token_end_final);
        }
    }
    Ok((true, json!({ "utf16Offset": next_proj })))
}

pub(super) fn exec_delete_backward(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let by_word = parse_delete_unit_word(opt_str(map, "unit")?)?;
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();

    if !is_collapsed {
        return delete_non_collapsed_selection(session, &story);
    }

    let para_id = ordered.start.paragraph_id;
    let proj_offset = u32_to_usize(ordered.start.utf16_offset);
    let part_id = ordered.start.part_id;
    let final_offset = session.projected_to_final_before(&story, para_id, proj_offset);

    if final_offset > 0 {
        let prev_final = {
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, para_id)
                .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
            let text = project_final_paragraph_text(para);
            prev_boundary_utf16(&text, final_offset, by_word)
        };
        if prev_final >= final_offset {
            return Ok((false, json!({})));
        }
        delete_paragraph_final_span(session, &story, &part_id, para_id, prev_final, final_offset)?;
        session.set_pending_run_props(None);
        let prev_proj = session.final_to_projected_offset(&story, para_id, prev_final);
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset: prev_proj,
            },
        ))?;
        return Ok((true, json!({ "utf16Offset": prev_proj })));
    }

    join_with_previous_paragraph(session, &story, &part_id, para_id)
}

pub(super) fn exec_delete_forward(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let by_word = parse_delete_unit_word(opt_str(map, "unit")?)?;
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();

    if !is_collapsed {
        return delete_non_collapsed_selection(session, &story);
    }

    let para_id = ordered.start.paragraph_id;
    let proj_offset = u32_to_usize(ordered.start.utf16_offset);
    let part_id = ordered.start.part_id;
    let final_offset = session.projected_to_final_after(&story, para_id, proj_offset);

    let (para_len16, next_final) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let para = find_element_in_part(part, para_id)
            .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
        let text = project_final_paragraph_text(para);
        let len16 = text.encode_utf16().count();
        (len16, next_boundary_utf16(&text, final_offset, by_word))
    };

    if final_offset < para_len16 && next_final > final_offset {
        delete_paragraph_final_span(session, &story, &part_id, para_id, final_offset, next_final)?;
        session.set_pending_run_props(None);
        let next_proj = session.final_to_projected_offset(&story, para_id, final_offset);
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset: next_proj,
            },
        ))?;
        return Ok((true, json!({ "utf16Offset": next_proj })));
    }

    join_with_next_paragraph(session, &story, &part_id, para_id, final_offset)
}

pub(super) fn delete_paragraph_final_span(
    session: &mut EditorSession,
    story: &StoryScope,
    part_id: &rocx_contracts::PartId,
    para_id: NodeId,
    start: usize,
    end: usize,
) -> Result<(), CommandError> {
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        if let Some(cfg) = tracked.as_ref() {
            TrackedAuthoringEngine::delete_range(store, part_id, para_id, start, end, cfg)?;
        } else {
            store.transact_story(
                story.clone(),
                [TreeDocOp::DeleteText {
                    paragraph_id: para_id,
                    start,
                    end,
                }],
                TransactionOptions::with_history(false),
            )?;
        }
        let mark = SelectionMark {
            paragraph_id: para_id,
            start,
            end: start,
        };
        Ok(((), Some(mark)))
    })
}

pub(super) fn delete_non_collapsed_selection(
    session: &mut EditorSession,
    story: &StoryScope,
) -> Result<(bool, Value), CommandError> {
    if let Some(drawing_id) = session.selection().selected_drawing()
        && session.selection().is_caret_collapsed()
    {
        ensure_selection_editable(session)?;
        if session.is_tracked_authoring() {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        let op =
            super::super::structure::delete_selected_drawing_or_embedded_op(session, drawing_id);
        session.transact_story(story.clone(), [op], TransactionOptions::interactive())?;
        session.set_pending_run_props(None);
        let mut next_sel = session.selection().clone();
        next_sel.set_selected_drawing(None);
        session.set_selection(next_sel)?;
        return Ok((
            true,
            json!({ "utf16Offset": session.selection().focus().utf16_offset }),
        ));
    }
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let rev_before = session.store().revision();
    let (target_para, proj_off) = session.delete_non_collapsed_for_current_mode(story, &ordered)?;
    let changed = session.store().revision() != rev_before;
    if !changed {
        return Ok((false, json!({})));
    }
    session.set_pending_run_props(None);
    session.set_selection(DocumentSelection::collapsed(
        story.clone(),
        CaretPosition {
            part_id,
            paragraph_id: target_para,
            utf16_offset: proj_off,
        },
    ))?;
    Ok((true, json!({ "utf16Offset": proj_off })))
}

pub(super) fn join_with_previous_paragraph(
    session: &mut EditorSession,
    story: &StoryScope,
    part_id: &rocx_contracts::PartId,
    para_id: NodeId,
) -> Result<(bool, Value), CommandError> {
    let prev_info = {
        let Some(part) = story_part(session.package(), story) else {
            return Ok((false, json!({})));
        };
        adjacent_sibling_paragraph(&part.root, para_id, true).and_then(|prev_id| {
            let prev_elem = find_element_in_part(part, prev_id)?;
            let prev_len16 = project_final_paragraph_text(prev_elem)
                .encode_utf16()
                .count();
            Some((prev_id, prev_len16))
        })
    };
    let Some((prev_id, prev_len16)) = prev_info else {
        return Ok((false, json!({})));
    };
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        if let Some(cfg) = tracked.as_ref() {
            TrackedAuthoringEngine::join_paragraphs(store, part_id, prev_id, para_id, cfg)?;
        } else {
            store.transact_story(
                story.clone(),
                [TreeDocOp::JoinParagraphs {
                    first_id: prev_id,
                    second_id: para_id,
                }],
                TransactionOptions::with_history(false),
            )?;
        }
        let mark = SelectionMark {
            paragraph_id: prev_id,
            start: prev_len16,
            end: prev_len16,
        };
        Ok(((), Some(mark)))
    })?;
    session.set_pending_run_props(None);
    let prev_proj = session.final_to_projected_offset(story, prev_id, prev_len16);
    session.set_selection(DocumentSelection::collapsed(
        story.clone(),
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: prev_id,
            utf16_offset: prev_proj,
        },
    ))?;
    Ok((
        true,
        json!({ "paragraphId": prev_id.0, "utf16Offset": prev_proj }),
    ))
}

pub(super) fn join_with_next_paragraph(
    session: &mut EditorSession,
    story: &StoryScope,
    part_id: &rocx_contracts::PartId,
    para_id: NodeId,
    final_offset: usize,
) -> Result<(bool, Value), CommandError> {
    let next_id = {
        let Some(part) = story_part(session.package(), story) else {
            return Ok((false, json!({})));
        };
        adjacent_sibling_paragraph(&part.root, para_id, false)
    };
    let Some(next_para) = next_id else {
        return Ok((false, json!({})));
    };
    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        if let Some(cfg) = tracked.as_ref() {
            TrackedAuthoringEngine::join_paragraphs(store, part_id, para_id, next_para, cfg)?;
        } else {
            store.transact_story(
                story.clone(),
                [TreeDocOp::JoinParagraphs {
                    first_id: para_id,
                    second_id: next_para,
                }],
                TransactionOptions::with_history(false),
            )?;
        }
        let mark = SelectionMark {
            paragraph_id: para_id,
            start: final_offset,
            end: final_offset,
        };
        Ok(((), Some(mark)))
    })?;
    session.set_pending_run_props(None);
    let proj_u32 = session.final_to_projected_offset(story, para_id, final_offset);
    session.set_selection(DocumentSelection::collapsed(
        story.clone(),
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: para_id,
            utf16_offset: proj_u32,
        },
    ))?;
    Ok((
        true,
        json!({ "paragraphId": para_id.0, "utf16Offset": proj_u32 }),
    ))
}

pub(super) fn exec_split_paragraph(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let tail_style_id = opt_str(map, "tailStyleId")?.map(ToOwned::to_owned);
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();

    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();

    let (split_para_id, split_off_final, new_para) =
        session.with_atomic_package_undo(story.clone(), selection_before, |store| {
            let (split_para, split_off) = if !is_collapsed {
                delete_non_collapsed_in_store(
                    store,
                    &story,
                    &ordered,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: tracked.as_ref(),
                    },
                )?
            } else {
                let p = ordered.start.paragraph_id;
                let proj_off = u32_to_usize(ordered.start.utf16_offset);
                let f = story_part(store.package(), &story)
                    .and_then(|part| find_element_in_part(part, p).map(|para| (part, para)))
                    .map_or(proj_off, |(part, para)| {
                        ParagraphOffsetMap::build_in_part(part, para, mode, &filter)
                            .proj_to_final_insert(proj_off)
                    });
                (p, f)
            };

            let effective_tail_style_id = resolve_split_tail_style_id(
                store,
                &story,
                split_para,
                split_off,
                mode,
                &filter,
                tail_style_id,
            );

            let created_tail = if let Some(cfg) = tracked.as_ref() {
                TrackedAuthoringEngine::split_paragraph(
                    store, &part_id, split_para, split_off, cfg,
                )?;
                let tail_id = find_paragraph_after_in_store(store, &story, split_para);
                if let Some(style_id) = effective_tail_style_id.as_deref()
                    && let Some(part) = story_part(store.package(), &story)
                    && let Some(tail_elem) = find_element_in_part(part, tail_id)
                {
                    let mut props = super::super::formatting::extract_paragraph_d8(tail_elem);
                    super::super::formatting::remove_props(&mut props, &["pStyle"]);
                    props.push(OoxmlProperty::val("pStyle", style_id));
                    TrackedAuthoringEngine::set_paragraph_properties(
                        store, &part_id, tail_id, props, cfg,
                    )?;
                }
                tail_id
            } else {
                let change = store.transact_story(
                    story.clone(),
                    [TreeDocOp::SplitParagraph {
                        paragraph_id: split_para,
                        offset: split_off,
                        tail_style_id: effective_tail_style_id,
                    }],
                    TransactionOptions::with_history(false),
                )?;
                find_created_in_store(store, &story, &change.created_nodes, split_para)
            };
            let mark = SelectionMark {
                paragraph_id: created_tail,
                start: 0,
                end: 0,
            };
            Ok(((split_para, split_off, created_tail), Some(mark)))
        })?;

    session.set_pending_run_props(None);
    session.set_selection(DocumentSelection::collapsed(
        story,
        CaretPosition {
            part_id,
            paragraph_id: new_para,
            utf16_offset: 0,
        },
    ))?;
    try_auto_superscript_preceding_ordinal(session, split_para_id, split_off_final);
    Ok((true, json!({ "paragraphId": new_para.0 })))
}

pub(super) fn resolve_split_tail_style_id(
    store: &TreePackageStore,
    story: &StoryScope,
    split_para: NodeId,
    split_off: usize,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    explicit_tail_style: Option<String>,
) -> Option<String> {
    if explicit_tail_style.is_some() {
        return explicit_tail_style;
    }
    let part = story_part(store.package(), story)?;
    let para = find_element_in_part(part, split_para)?;
    let total_final = ParagraphOffsetMap::build_in_part(part, para, mode, filter).total_final();
    if split_off != total_final {
        return None;
    }
    let head_props = super::super::formatting::extract_paragraph_d8(para);
    let head_style_id = head_props
        .iter()
        .find(|p| p.local_name == "pStyle")
        .and_then(|p| p.attributes.get("val").map(String::as_str))
        .unwrap_or("Normal");
    let def = get_style(store.package(), head_style_id)?;
    let next_id = def
        .next
        .filter(|id| !id.is_empty() && id != head_style_id)?;
    get_style(store.package(), &next_id)?;
    Some(next_id)
}

pub(super) fn exec_insert_tab(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let target_para = session.ordered_selection().start.paragraph_id;
    let insert_offset = session.projected_to_final_caret(
        session.selection().story(),
        target_para,
        u32_to_usize(session.ordered_selection().start.utf16_offset),
    );
    let result = exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertTab {
        paragraph_id,
        offset,
    })?;
    if result.0 {
        try_auto_superscript_preceding_ordinal(session, target_para, insert_offset);
    }
    Ok(result)
}

pub(super) fn exec_insert_hard_break(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let target_para = session.ordered_selection().start.paragraph_id;
    let insert_offset = session.projected_to_final_caret(
        session.selection().story(),
        target_para,
        u32_to_usize(session.ordered_selection().start.utf16_offset),
    );
    let result = exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertHardBreak {
        paragraph_id,
        offset,
    })?;
    if result.0 {
        try_auto_superscript_preceding_ordinal(session, target_para, insert_offset);
    }
    Ok(result)
}

pub(super) fn exec_insert_page_break(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertPageBreak {
        paragraph_id,
        offset,
    })
}

pub(super) fn exec_inline_atom<F>(
    session: &mut EditorSession,
    build_op: F,
) -> Result<(bool, Value), CommandError>
where
    F: FnOnce(NodeId, usize) -> TreeDocOp,
{
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let target_para = ordered.start.paragraph_id;
    let insert_offset = session.projected_to_final_caret(
        &story,
        target_para,
        u32_to_usize(ordered.start.utf16_offset),
    );

    let mut ops = if is_collapsed {
        Vec::new()
    } else {
        session.build_delete_selection_ops(&story, &ordered)?
    };
    ops.push(build_op(target_para, insert_offset));
    session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    session.set_pending_run_props(None);

    let final_clamped = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, target_para))
        .map_or(insert_offset, |p| {
            let max_len = project_final_paragraph_text(p).encode_utf16().count();
            (insert_offset + 1).min(max_len)
        });
    let clamped_u32 = session.final_to_projected_offset(&story, target_para, final_clamped);
    session.set_selection(DocumentSelection::collapsed(
        story,
        CaretPosition {
            part_id,
            paragraph_id: target_para,
            utf16_offset: clamped_u32,
        },
    ))?;
    Ok((true, json!({ "utf16Offset": clamped_u32 })))
}

fn is_single_ordinal_trigger(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(
        (chars.next(), chars.next()),
        (
            Some(
                ' ' | '\u{00A0}'
                    | '.'
                    | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | ')'
                    | ']'
                    | '}'
                    | '"'
                    | '\''
                    | '”'
                    | '’'
            ),
            None
        )
    )
}

fn utf16_to_byte_offset(text: &str, target_utf16: usize) -> Option<usize> {
    let mut seen_u16 = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if seen_u16 == target_utf16 {
            return Some(byte_idx);
        }
        seen_u16 = seen_u16.saturating_add(ch.len_utf16());
        if seen_u16 > target_utf16 {
            return None;
        }
    }
    (seen_u16 == target_utf16).then_some(text.len())
}

fn byte_to_utf16_offset(text: &str, target_byte: usize) -> usize {
    text[..target_byte.min(text.len())]
        .chars()
        .map(char::len_utf16)
        .sum()
}

/// Formats the suffix of a valid ordinal immediately preceding `token_end_utf16` as superscript
/// in a separate atomic undo entry so the first undo reverts only the superscript.
fn try_auto_superscript_preceding_ordinal(
    session: &mut EditorSession,
    paragraph_id: NodeId,
    token_end_utf16: usize,
) {
    use rocx_layout::{
        MarkupWalkOptions, VerticalAlign, resolve_document_main_language,
        walk_paragraph_inlines_for_mode, walker::InlineToken,
    };
    use rocx_proof::ordinals::{
        leading_ascii_digits_len, ordinal_superscript_suffix_byte_range, trailing_token_start,
    };

    if token_end_utf16 == 0 {
        return;
    }
    let story = session.selection().story().clone();
    let (part_id, ops) = {
        let Some((part_id, part)) = super::story_part_and_id(session.package(), &story) else {
            return;
        };
        let Some(para) = find_element_in_part(part, paragraph_id) else {
            return;
        };
        let full_text = project_final_paragraph_text(para);
        let Some(prefix_byte_end) = utf16_to_byte_offset(&full_text, token_end_utf16) else {
            return;
        };
        let text_before = &full_text[..prefix_byte_end];

        // Fast exit for normal non-ordinal words before building the style cascade.
        let token_start = trailing_token_start(text_before);
        let token = &text_before[token_start..];
        let digit_len = leading_ascii_digits_len(token);
        if digit_len == 0 || digit_len >= token.len() {
            return;
        }
        let probe_start_u16 = byte_to_utf16_offset(text_before, token_start + digit_len);
        let probe_end_u16 = token_end_utf16;

        let cascade = super::super::formatting::build_cascade(session);
        let para_style = super::super::formatting::resolve_para_with_cascade(&cascade, para);
        let mut no_comments = Vec::new();
        let walked = walk_paragraph_inlines_for_mode(
            session.package(),
            &part_id,
            &cascade,
            &para_style,
            para,
            MarkupWalkOptions {
                mode: MarkupViewMode::NoMarkup,
                filter: session.markup_filter(),
                catalog: None,
                enclosing_block_rev: None,
                block_allow_del_text: false,
            },
            &mut no_comments,
        );

        let mut run_lang: Option<String> = None;
        for tok in &walked.tokens {
            if let InlineToken::Text {
                utf16_start,
                utf16_len,
                style,
                vanish: false,
                ..
            } = tok
            {
                let start = u32_to_usize(*utf16_start);
                let end = start.saturating_add(u32_to_usize(*utf16_len));
                if end <= probe_start_u16 || start >= probe_end_u16 {
                    continue;
                }
                if style.no_proof() || style.vertical_align == VerticalAlign::Superscript {
                    return;
                }
                if run_lang.is_none()
                    && let Some(lang) = style.lang.as_deref()
                {
                    run_lang = Some(lang.to_owned());
                }
            }
        }

        let lang = run_lang
            .or_else(|| {
                para_style
                    .default_run_style
                    .lang
                    .as_deref()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| resolve_document_main_language(session.package()));

        let Some((suf_byte_start, suf_byte_end)) =
            ordinal_superscript_suffix_byte_range(text_before, &lang)
        else {
            return;
        };
        let suffix_start_u16 = byte_to_utf16_offset(text_before, suf_byte_start);
        let suffix_end_u16 = byte_to_utf16_offset(text_before, suf_byte_end);
        if suffix_start_u16 >= suffix_end_u16 {
            return;
        }

        let slices =
            super::super::formatting::run_slices_in_range(para, suffix_start_u16, suffix_end_u16);
        if slices.is_empty() {
            return;
        }
        let ops: Vec<(usize, usize, Vec<OoxmlProperty>)> = slices
            .into_iter()
            .map(|(s, e, run)| {
                let mut props = super::super::formatting::extract_run_elem_d8_props(run);
                super::super::formatting::remove_props(&mut props, &["vertAlign"]);
                props.push(OoxmlProperty::val("vertAlign", "superscript"));
                (s, e, props)
            })
            .collect();
        (part_id, ops)
    };

    let tracked = session.tracked_authoring_config_opt();
    let selection_before = Some(session.final_selection_mark());
    let selection_after = selection_before;
    let _ = session.with_atomic_package_undo(story.clone(), selection_before, |store| {
        for (start, end, properties) in ops {
            if let Some(cfg) = tracked.as_ref() {
                TrackedAuthoringEngine::set_run_properties(
                    store,
                    &part_id,
                    paragraph_id,
                    start,
                    end,
                    properties,
                    cfg,
                )?;
            } else {
                store.transact_story(
                    story.clone(),
                    [TreeDocOp::SetRunProperties {
                        paragraph_id,
                        start,
                        end,
                        properties,
                    }],
                    TransactionOptions::with_history(false),
                )?;
            }
        }
        Ok(((), selection_after))
    });
    session.set_pending_run_props(None);
}

#[cfg(test)]
mod ordinal_superscript_tests {
    use rocx_contracts::CommandId;
    use rocx_layout::{
        MarkupWalkOptions, VerticalAlign, walk_paragraph_inlines_for_mode, walker::InlineToken,
    };
    use rocx_store::{OoxmlPackage, project_final_paragraph_text};
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::session::{EditorSession, SessionConfig};

    fn cmd(name: &str) -> CommandId {
        CommandId::new(name).expect("valid command id")
    }

    fn exec(session: &mut EditorSession, name: &str, params: serde_json::Value) {
        session
            .execute_command(CommandRequest::new(cmd(name), params))
            .unwrap_or_else(|e| panic!("{name} failed: {e}"));
    }

    fn blank_session() -> EditorSession {
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("session")
    }

    fn type_chars(session: &mut EditorSession, s: &str) {
        for ch in s.chars() {
            exec(
                session,
                "edit.insertText",
                json!({ "text": ch.to_string() }),
            );
        }
    }

    fn first_para_tokens(
        session: &EditorSession,
        para_idx: usize,
    ) -> Vec<(String, VerticalAlign, bool, Option<String>, f32)> {
        let part_id = session.package().main_part_id().clone();
        let part = session.package().main_part();
        let pid = session.store().body().index().paragraphs()[para_idx];
        let para = rocx_store::ops::find_element_in_part(part, pid).expect("para");
        let cascade = super::super::super::formatting::build_cascade(session);
        let para_style = super::super::super::formatting::resolve_para_with_cascade(&cascade, para);
        let mut no_comments = Vec::new();
        let walked = walk_paragraph_inlines_for_mode(
            session.package(),
            &part_id,
            &cascade,
            &para_style,
            para,
            MarkupWalkOptions {
                mode: rocx_contracts::MarkupViewMode::NoMarkup,
                filter: session.markup_filter(),
                catalog: None,
                enclosing_block_rev: None,
                block_allow_del_text: false,
            },
            &mut no_comments,
        );
        walked
            .tokens
            .into_iter()
            .filter_map(|tok| match tok {
                InlineToken::Text {
                    text,
                    style,
                    vanish: false,
                    ..
                } => Some((
                    text,
                    style.vertical_align,
                    style.is_bold(),
                    style.font_family.as_deref().map(str::to_owned),
                    style.font_size_pt,
                )),
                _ => None,
            })
            .collect()
    }

    fn para_text(session: &EditorSession, para_idx: usize) -> String {
        let part = session.package().main_part();
        let pid = session.store().body().index().paragraphs()[para_idx];
        let para = rocx_store::ops::find_element_in_part(part, pid).expect("para");
        project_final_paragraph_text(para)
    }

    fn range_vertical_aligns(
        session: &EditorSession,
        para_idx: usize,
    ) -> Vec<(String, VerticalAlign)> {
        first_para_tokens(session, para_idx)
            .into_iter()
            .map(|(t, va, _, _, _)| (t, va))
            .collect()
    }

    #[test]
    fn typing_english_ordinal_superscripts_suffix_preserves_props_and_separates_undo() {
        let mut s = blank_session();
        exec(&mut s, "text.bold", json!({ "value": true }));
        exec(&mut s, "text.fontFamily", json!({ "family": "Georgia" }));
        exec(&mut s, "text.fontSize", json!({ "sizePt": 14.0 }));
        type_chars(&mut s, "1st ");
        type_chars(&mut s, "x");

        assert_eq!(para_text(&s, 0), "1st x");
        let toks = first_para_tokens(&s, 0);
        // "st" is superscript and preserves bold/font/size; "1", " ", "x" are baseline.
        let mut saw_sup_st = false;
        let mut saw_base_space = false;
        let mut saw_base_x = false;
        for (text, va, bold, font, size) in &toks {
            assert!(*bold, "bold must be preserved on {text:?}");
            assert_eq!(
                font.as_deref(),
                Some("Georgia"),
                "font must be preserved on {text:?}"
            );
            assert_eq!(*size, 14.0, "size must be preserved on {text:?}");
            if text == "st" {
                assert_eq!(*va, VerticalAlign::Superscript);
                saw_sup_st = true;
            }
            if text.contains(' ') {
                assert_eq!(*va, VerticalAlign::Baseline);
                saw_base_space = true;
            }
            if text.contains('x') {
                assert_eq!(*va, VerticalAlign::Baseline);
                saw_base_x = true;
            }
        }
        assert!(saw_sup_st, "tokens: {toks:?}");
        assert!(saw_base_space, "tokens: {toks:?}");
        assert!(saw_base_x, "tokens: {toks:?}");
        assert!(s.pending_run_props().is_none());

        // Separate undo check on fresh session: first undo reverts ONLY superscript; second reverts space.
        let mut u = blank_session();
        type_chars(&mut u, "1st ");
        assert!(
            range_vertical_aligns(&u, 0)
                .iter()
                .any(|(t, va)| t == "st" && *va == VerticalAlign::Superscript)
        );
        exec(&mut u, "edit.undo", json!({}));
        assert_eq!(para_text(&u, 0), "1st ");
        assert!(
            range_vertical_aligns(&u, 0)
                .iter()
                .all(|(_, va)| *va == VerticalAlign::Baseline)
        );
        exec(&mut u, "edit.undo", json!({}));
        assert_eq!(para_text(&u, 0), "1st");
    }

    #[test]
    fn multi_char_paste_and_non_superscript_languages_do_not_superscript() {
        // Multi-char paste does NOT auto-superscript.
        let mut pasted = blank_session();
        exec(&mut pasted, "edit.insertText", json!({ "text": "1st " }));
        assert!(
            range_vertical_aligns(&pasted, 0)
                .iter()
                .all(|(_, va)| *va == VerticalAlign::Baseline)
        );

        // Spanish `1a ` does NOT auto-superscript.
        let mut es = blank_session();
        exec(
            &mut es,
            "proof.setRunLanguage",
            json!({ "lang": "es-ES", "scope": "document" }),
        );
        type_chars(&mut es, "1a ");
        assert!(
            range_vertical_aligns(&es, 0)
                .iter()
                .all(|(_, va)| *va == VerticalAlign::Baseline)
        );

        // German `1. ` does NOT auto-superscript.
        let mut de = blank_session();
        exec(
            &mut de,
            "proof.setRunLanguage",
            json!({ "lang": "de-DE", "scope": "document" }),
        );
        type_chars(&mut de, "1. ");
        assert!(
            range_vertical_aligns(&de, 0)
                .iter()
                .all(|(_, va)| *va == VerticalAlign::Baseline)
        );

        // noProof run does NOT auto-superscript.
        let mut np = blank_session();
        type_chars(&mut np, "1st");
        exec(&mut np, "edit.selectAll", json!({}));
        exec(&mut np, "proof.setRunLanguage", json!({ "noProof": true }));
        exec(
            &mut np,
            "edit.moveCaret",
            json!({ "unit": "document", "direction": "end" }),
        );
        exec(&mut np, "edit.insertText", json!({ "text": " " }));
        assert!(
            range_vertical_aligns(&np, 0)
                .iter()
                .all(|(_, va)| *va == VerticalAlign::Baseline)
        );
    }

    #[test]
    fn french_ordinals_and_punctuation_tab_break_split_and_track_changes_work() {
        // French `1er ` and `2ème ` superscript `er` and `ème`.
        let mut fr = blank_session();
        type_chars(&mut fr, "1er");
        exec(&mut fr, "edit.selectAll", json!({}));
        exec(&mut fr, "proof.setRunLanguage", json!({ "lang": "fr-FR" }));
        exec(
            &mut fr,
            "edit.moveCaret",
            json!({ "unit": "document", "direction": "end" }),
        );
        exec(&mut fr, "edit.insertText", json!({ "text": " " }));
        assert!(
            range_vertical_aligns(&fr, 0)
                .iter()
                .any(|(t, va)| t == "er" && *va == VerticalAlign::Superscript),
            "tokens: {:?}",
            range_vertical_aligns(&fr, 0)
        );

        let mut fr2 = blank_session();
        type_chars(&mut fr2, "2ème");
        exec(&mut fr2, "edit.selectAll", json!({}));
        exec(&mut fr2, "proof.setRunLanguage", json!({ "lang": "fr-FR" }));
        exec(
            &mut fr2,
            "edit.moveCaret",
            json!({ "unit": "document", "direction": "end" }),
        );
        exec(&mut fr2, "edit.insertText", json!({ "text": "," }));
        assert!(
            range_vertical_aligns(&fr2, 0)
                .iter()
                .any(|(t, va)| t == "ème" && *va == VerticalAlign::Superscript),
            "tokens: {:?}",
            range_vertical_aligns(&fr2, 0)
        );

        // splitParagraph triggers superscript on preceding paragraph.
        let mut sp = blank_session();
        type_chars(&mut sp, "1st");
        exec(&mut sp, "edit.splitParagraph", json!({}));
        assert!(
            range_vertical_aligns(&sp, 0)
                .iter()
                .any(|(t, va)| t == "st" && *va == VerticalAlign::Superscript)
        );

        // insertTab triggers superscript.
        let mut tb = blank_session();
        type_chars(&mut tb, "2nd");
        exec(&mut tb, "edit.insertTab", json!({}));
        assert!(
            range_vertical_aligns(&tb, 0)
                .iter()
                .any(|(t, va)| t == "nd" && *va == VerticalAlign::Superscript)
        );

        // insertHardBreak triggers superscript.
        let mut hb = blank_session();
        type_chars(&mut hb, "3rd");
        exec(&mut hb, "edit.insertHardBreak", json!({}));
        assert!(
            range_vertical_aligns(&hb, 0)
                .iter()
                .any(|(t, va)| t == "rd" && *va == VerticalAlign::Superscript)
        );

        // Track changes enabled still superscripts `st` (tracked runs may split `"s"` and `"t"`).
        let mut tc = blank_session();
        exec(&mut tc, "review.toggleTrackChanges", json!({}));
        type_chars(&mut tc, "1st ");
        let tc_aligns = range_vertical_aligns(&tc, 0);
        let sup_text: String = tc_aligns
            .iter()
            .filter(|(_, va)| *va == VerticalAlign::Superscript)
            .map(|(t, _)| t.as_str())
            .collect();
        assert_eq!(sup_text, "st", "tracked tokens: {tc_aligns:?}");
    }
}
