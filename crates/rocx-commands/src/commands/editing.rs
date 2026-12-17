//! Text editing, paragraph splitting, navigation, undo/redo, format painter, and IME commands.

use std::collections::BTreeMap;

use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId};
use rocx_layout::{BlockBox, CaretPosition, caret_at};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, NodeKind, OoxmlElement, OoxmlProperty,
    SelectionMark, StoreRejection, StoryScope, TransactionOptions, TreeDocOp, TreePackageStore,
    XmlNamespace, get_style, is_valid_xml_text, ops::find_element_in_part,
    project_final_paragraph_text,
};
use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;

use super::formatting::{build_cascade, is_xml_safe, resolve_para_with_cascade};
use super::query::collect_document_object_inventory;
use super::{
    RegisteredCommand, check_paragraphs_unprotected, check_selection_editable,
    collect_story_paragraphs, enabled_state, ensure_selection_editable, localized_disabled,
    localized_reason, obj_or_empty, opt_bool, opt_node_id, opt_str, opt_u32, opt_u64, register_cmd,
    reject_unknown_keys, req_node_id, req_str, story_part, story_part_and_id, u32_to_usize,
    usize_to_u32,
};
use crate::clipboard::{PasteMode, export_range_selection, insert_clip_blocks_at};
use crate::error::CommandError;
use crate::markup_map::ParagraphOffsetMap;
use crate::selection::{CaretDirection, CaretMoveUnit, DocumentSelection, OrderedSelection};
use crate::session::{
    EditorSession, FormatPainterState, TrackedDeleteView, delete_non_collapsed_in_store,
};

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "edit.insertText",
        true,
        false,
        can_edit_selection,
        exec_insert_text,
    );
    register_cmd(
        entries,
        "insert.symbol",
        true,
        false,
        can_edit_selection,
        exec_insert_symbol,
    );
    register_cmd(
        entries,
        "nav.goTo",
        false,
        false,
        can_select_all,
        exec_nav_go_to,
    );
    register_cmd(
        entries,
        "edit.deleteBackward",
        true,
        false,
        can_edit_selection,
        exec_delete_backward,
    );
    register_cmd(
        entries,
        "edit.deleteForward",
        true,
        false,
        can_edit_selection,
        exec_delete_forward,
    );
    register_cmd(
        entries,
        "edit.splitParagraph",
        true,
        false,
        can_edit_selection,
        exec_split_paragraph,
    );
    register_cmd(
        entries,
        "edit.insertTab",
        true,
        true,
        can_edit_selection,
        exec_insert_tab,
    );
    register_cmd(
        entries,
        "edit.insertHardBreak",
        true,
        true,
        can_edit_selection,
        exec_insert_hard_break,
    );
    register_cmd(
        entries,
        "edit.insertPageBreak",
        true,
        true,
        can_edit_selection,
        exec_insert_page_break,
    );
    register_cmd(
        entries,
        "edit.selectAll",
        false,
        false,
        can_select_all,
        exec_select_all,
    );
    register_cmd(
        entries,
        "edit.moveCaret",
        false,
        false,
        can_select_all,
        exec_move_caret,
    );
    register_cmd(
        entries,
        "edit.moveRange",
        true,
        true,
        can_edit_selection,
        exec_move_range,
    );
    register_cmd(entries, "edit.undo", true, false, can_undo, exec_undo);
    register_cmd(entries, "edit.redo", true, false, can_redo, exec_redo);
    register_cmd(
        entries,
        "edit.formatPainterToggle",
        false,
        false,
        can_format_painter_toggle,
        exec_format_painter_toggle,
    );
    register_cmd(
        entries,
        "edit.formatPainterApply",
        true,
        true,
        can_format_painter_apply,
        exec_format_painter_apply,
    );
    register_cmd(
        entries,
        "ime.start",
        true,
        false,
        can_edit_selection,
        exec_ime_start,
    );
    register_cmd(
        entries,
        "ime.update",
        true,
        false,
        can_ime_active,
        exec_ime_update,
    );
    register_cmd(
        entries,
        "ime.commit",
        true,
        false,
        can_ime_active,
        exec_ime_commit,
    );
    register_cmd(
        entries,
        "ime.cancel",
        false,
        false,
        can_ime_active,
        exec_ime_cancel,
    );
}

fn can_edit_selection(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

fn can_select_all(session: &EditorSession) -> super::CanExecuteState {
    let story = session.selection().story().clone();
    if session.story_has_any_paragraph(&story) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_undo(session: &EditorSession) -> super::CanExecuteState {
    if session.store().can_undo() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.nothingToUndo")
    }
}

fn can_redo(session: &EditorSession) -> super::CanExecuteState {
    if session.store().can_redo() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.nothingToRedo")
    }
}

fn can_format_painter_toggle(session: &EditorSession) -> super::CanExecuteState {
    enabled_state(session.format_painter().active)
}

fn can_format_painter_apply(session: &EditorSession) -> super::CanExecuteState {
    if !session.format_painter().active {
        return localized_disabled(session, "disabledReason.noCopiedFormatting");
    }
    can_edit_selection(session)
}

fn can_ime_active(session: &EditorSession) -> super::CanExecuteState {
    if session.ime().active().is_some() {
        enabled_state(true)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn merge_pending_run_props(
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

fn resolve_insert_run_props(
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
    let base = super::formatting::extract_run_d8_props_at_offset(para, start_final);
    Ok(merge_pending_run_props(Some(&base), Some(extra)))
}

fn insert_text_with_optional_props(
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

fn exec_insert_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let text = req_str(map, "text")?;
    let replace_selection = opt_bool(map, "replaceSelection")?.unwrap_or(true);
    let (changed, next_proj) =
        insert_text_with_optional_props(session, text, replace_selection, None)?;
    if !changed {
        return Ok((false, json!({})));
    }
    Ok((true, json!({ "utf16Offset": next_proj })))
}

fn exec_delete_backward(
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

fn exec_delete_forward(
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

fn delete_paragraph_final_span(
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

fn delete_non_collapsed_selection(
    session: &mut EditorSession,
    story: &StoryScope,
) -> Result<(bool, Value), CommandError> {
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

fn join_with_previous_paragraph(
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

fn join_with_next_paragraph(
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

fn exec_split_paragraph(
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

    let new_para = session.with_atomic_package_undo(story.clone(), selection_before, |store| {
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
            TrackedAuthoringEngine::split_paragraph(store, &part_id, split_para, split_off, cfg)?;
            let tail_id = find_paragraph_after_in_store(store, &story, split_para);
            if let Some(style_id) = effective_tail_style_id.as_deref()
                && let Some(part) = story_part(store.package(), &story)
                && let Some(tail_elem) = find_element_in_part(part, tail_id)
            {
                let mut props = super::formatting::extract_paragraph_d8(tail_elem);
                super::formatting::remove_props(&mut props, &["pStyle"]);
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
        Ok((created_tail, Some(mark)))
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
    Ok((true, json!({ "paragraphId": new_para.0 })))
}

fn resolve_split_tail_style_id(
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
    let head_props = super::formatting::extract_paragraph_d8(para);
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

fn exec_insert_tab(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertTab {
        paragraph_id,
        offset,
    })
}

fn exec_insert_hard_break(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertHardBreak {
        paragraph_id,
        offset,
    })
}

fn exec_insert_page_break(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_inline_atom(session, |paragraph_id, offset| TreeDocOp::InsertPageBreak {
        paragraph_id,
        offset,
    })
}

fn exec_inline_atom<F>(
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

fn exec_select_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let part_id = session.selection().part_id().clone();
    let (first_para, last_para, last_len) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let paras = collect_story_paragraphs(part);
        let Some(&first) = paras.first() else {
            return Ok((false, json!({})));
        };
        let &last = paras.last().unwrap_or(&first);
        let len = find_element_in_part(part, last).map_or(0, |e| {
            session.project_paragraph_text(e).encode_utf16().count()
        });
        (first, last, usize_to_u32(len)?)
    };
    session.set_pending_run_props(None);
    session.set_selection(DocumentSelection::new(
        story,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: first_para,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id,
            paragraph_id: last_para,
            utf16_offset: last_len,
        },
    )?)?;
    Ok((true, json!({})))
}

struct MoveRangeParams {
    source_start: CaretPosition,
    source_end: CaretPosition,
    target: CaretPosition,
    copy: bool,
}

struct MoveRangeGeometry {
    source_ordered: OrderedSelection,
    adj_target: (NodeId, usize),
}

fn req_u32(map: &serde_json::Map<String, Value>, key: &str) -> Result<u32, CommandError> {
    opt_u32(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required integer `{key}`")))
}

fn parse_move_range_params(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<MoveRangeParams, CommandError> {
    reject_unknown_keys(
        map,
        &[
            "sourceStartParagraphId",
            "sourceStartOffset",
            "sourceEndParagraphId",
            "sourceEndOffset",
            "targetParagraphId",
            "targetOffset",
            "copy",
        ],
    )?;
    let part_id = session.ordered_selection().start.part_id;
    let target = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id: req_node_id(map, "targetParagraphId")?,
        utf16_offset: req_u32(map, "targetOffset")?,
    };
    let copy = opt_bool(map, "copy")?.unwrap_or(false);

    let s_pid = opt_node_id(map, "sourceStartParagraphId")?;
    let s_off = opt_u32(map, "sourceStartOffset")?;
    let e_pid = opt_node_id(map, "sourceEndParagraphId")?;
    let e_off = opt_u32(map, "sourceEndOffset")?;

    let (source_start, source_end) = match (s_pid, s_off, e_pid, e_off) {
        (Some(sp), Some(so), Some(ep), Some(eo)) => (
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: sp,
                utf16_offset: so,
            },
            CaretPosition {
                part_id,
                paragraph_id: ep,
                utf16_offset: eo,
            },
        ),
        (None, None, None, None) => {
            if session.selection().is_collapsed() {
                return Err(CommandError::BadRequest(
                    "edit.moveRange requires source range or non-collapsed selection".to_owned(),
                ));
            }
            let ordered = session.ordered_selection();
            (ordered.start, ordered.end)
        }
        _ => {
            return Err(CommandError::BadRequest(
                "incomplete source range parameters for edit.moveRange".to_owned(),
            ));
        }
    };

    Ok(MoveRangeParams {
        source_start,
        source_end,
        target,
        copy,
    })
}

fn validate_para_offset_bound(
    session: &EditorSession,
    part: &rocx_store::OoxmlPart,
    para_id: NodeId,
    offset: u32,
) -> Result<(), CommandError> {
    let para = find_element_in_part(part, para_id).ok_or(StoreRejection::NodeNotFound)?;
    let len = session.project_paragraph_text(para).encode_utf16().count();
    if u32_to_usize(offset) > len {
        return Err(CommandError::BadRequest(format!(
            "offset {offset} exceeds paragraph length {len}"
        )));
    }
    Ok(())
}

fn compute_adjusted_target(
    session: &EditorSession,
    part: &rocx_store::OoxmlPart,
    req: &MoveRangeParams,
    indices: (usize, usize, usize),
) -> Result<(NodeId, usize), CommandError> {
    let (start_idx, end_idx, target_idx) = indices;
    let target_final = session.projected_to_final_caret(
        session.selection().story(),
        req.target.paragraph_id,
        u32_to_usize(req.target.utf16_offset),
    );
    let target_pos = (target_idx, req.target.utf16_offset);
    let start_pos = (start_idx, req.source_start.utf16_offset);
    if req.copy || target_pos < start_pos || target_idx > end_idx {
        return Ok((req.target.paragraph_id, target_final));
    }

    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let start_para = find_element_in_part(part, req.source_start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let start_map = ParagraphOffsetMap::build_in_part(part, start_para, mode, filter);
    let start_proj = u32_to_usize(req.source_start.utf16_offset);
    let end_proj = u32_to_usize(req.source_end.utf16_offset);

    if start_idx == end_idx {
        let deleted_len: usize = start_map
            .proj_to_final_ranges(start_proj, end_proj)
            .iter()
            .map(|(s, e)| e - s)
            .sum();
        return Ok((
            req.source_start.paragraph_id,
            target_final.saturating_sub(deleted_len),
        ));
    }

    let start_tail = start_map.proj_to_final_ranges(start_proj, start_map.total_proj());
    let start_final_caret = start_tail
        .first()
        .map_or_else(|| start_map.proj_to_final_insert(start_proj), |r| r.0);
    let end_para = find_element_in_part(part, req.source_end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let end_map = ParagraphOffsetMap::build_in_part(part, end_para, mode, filter);
    let end_head_deleted: usize = end_map
        .proj_to_final_ranges(0, end_proj)
        .iter()
        .map(|(s, e)| e - s)
        .sum();
    Ok((
        req.source_start.paragraph_id,
        start_final_caret + target_final.saturating_sub(end_head_deleted),
    ))
}

fn validate_move_range_geometry(
    session: &EditorSession,
    story: &StoryScope,
    req: &MoveRangeParams,
) -> Result<MoveRangeGeometry, CommandError> {
    let (part_id, part) = story_part_and_id(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let paras = collect_story_paragraphs(part);
    let find_idx = |pid: NodeId| {
        paras
            .iter()
            .position(|&id| id == pid)
            .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))
    };
    let start_idx = find_idx(req.source_start.paragraph_id)?;
    let end_idx = find_idx(req.source_end.paragraph_id)?;
    let target_idx = find_idx(req.target.paragraph_id)?;

    validate_para_offset_bound(
        session,
        part,
        req.source_start.paragraph_id,
        req.source_start.utf16_offset,
    )?;
    validate_para_offset_bound(
        session,
        part,
        req.source_end.paragraph_id,
        req.source_end.utf16_offset,
    )?;
    validate_para_offset_bound(
        session,
        part,
        req.target.paragraph_id,
        req.target.utf16_offset,
    )?;

    let start_pos = (start_idx, req.source_start.utf16_offset);
    let end_pos = (end_idx, req.source_end.utf16_offset);
    let target_pos = (target_idx, req.target.utf16_offset);
    if start_pos >= end_pos {
        return Err(CommandError::BadRequest(
            "edit.moveRange source range must be ordered and non-empty".to_owned(),
        ));
    }
    if !req.copy && target_pos >= start_pos && target_pos < end_pos {
        return Err(CommandError::BadRequest(
            "edit.moveRange target cannot lie inside source range".to_owned(),
        ));
    }

    let mut check_pids: Vec<NodeId> = if req.copy {
        vec![
            req.source_start.paragraph_id,
            req.source_end.paragraph_id,
            req.target.paragraph_id,
        ]
    } else {
        let mut span = paras[start_idx..=end_idx].to_vec();
        span.push(req.target.paragraph_id);
        span
    };
    check_pids.sort_unstable();
    check_pids.dedup();
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &check_pids)?;

    let adj_target = compute_adjusted_target(session, part, req, (start_idx, end_idx, target_idx))?;
    let source_ordered = OrderedSelection {
        start: req.source_start.clone(),
        end: req.source_end.clone(),
    };
    Ok(MoveRangeGeometry {
        source_ordered,
        adj_target,
    })
}

fn exec_move_range(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    ensure_selection_editable(session)?;
    let map = obj_or_empty(params)?;
    let req = parse_move_range_params(session, map)?;
    let story = session.selection().story().clone();
    let geom = validate_move_range_geometry(session, &story, &req)?;

    let (part_id, part) = story_part_and_id(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let clip_doc = export_range_selection(session, &part_id, part, &story, &geom.source_ordered)?;
    if clip_doc.is_empty() {
        return Ok((false, json!({ "moved": false, "copied": false })));
    }

    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();
    let selection_before = Some(session.final_selection_mark());
    let copy = req.copy;
    let source_ordered = geom.source_ordered;
    let adj_target = geom.adj_target;

    let (mutated, (dest_start_para, dest_start_final), (dest_end_para, dest_end_final)) =
        session.with_atomic_package_undo(story.clone(), selection_before, |store| {
            let rev_before = store.revision();
            if !copy {
                let _ = delete_non_collapsed_in_store(
                    store,
                    &story,
                    &source_ordered,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: None,
                    },
                )?;
            }
            let end_cursor = insert_clip_blocks_at(
                store,
                &story,
                adj_target,
                &clip_doc,
                &[],
                PasteMode::KeepSourceFormatting,
                None,
            )?;
            let mutated = store.revision() != rev_before;
            let mark = SelectionMark {
                paragraph_id: end_cursor.0,
                start: end_cursor.1,
                end: end_cursor.1,
            };
            Ok(((mutated, adj_target, end_cursor), Some(mark)))
        })?;

    session.set_pending_run_props(None);
    let dest_start_proj =
        session.final_to_projected_offset(&story, dest_start_para, dest_start_final);
    let dest_end_proj = session.final_to_projected_offset(&story, dest_end_para, dest_end_final);
    session.set_selection(DocumentSelection::new(
        story,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: dest_start_para,
            utf16_offset: dest_start_proj,
        },
        CaretPosition {
            part_id,
            paragraph_id: dest_end_para,
            utf16_offset: dest_end_proj,
        },
    )?)?;

    Ok((
        mutated,
        json!({
            "moved": mutated && !copy,
            "copied": mutated && copy,
            "targetParagraphId": dest_start_para.0,
            "targetOffset": dest_start_proj,
            "endParagraphId": dest_end_para.0,
            "endOffset": dest_end_proj,
        }),
    ))
}

fn exec_move_caret(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let unit = match opt_str(map, "unit")?.unwrap_or("char") {
        "char" | "character" | "grapheme" => CaretMoveUnit::Char,
        "word" => CaretMoveUnit::Word,
        "line" => CaretMoveUnit::Line,
        "paragraph" | "paragraphBoundary" => CaretMoveUnit::ParagraphBoundary,
        "document" | "documentBoundary" => CaretMoveUnit::DocumentBoundary,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported moveCaret unit `{other}`"
            )));
        }
    };
    let dir = match req_str(map, "direction")? {
        "left" | "backward" => CaretDirection::Left,
        "right" | "forward" => CaretDirection::Right,
        "up" => CaretDirection::Up,
        "down" => CaretDirection::Down,
        "start" | "home" => CaretDirection::Start,
        "end" => CaretDirection::End,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported moveCaret direction `{other}`"
            )));
        }
    };
    let extend = opt_bool(map, "extend")?.unwrap_or(false);
    let before = session.selection().clone();
    session.set_pending_run_props(None);
    session.move_caret(unit, dir, extend)?;
    let moved = session.selection() != &before;
    Ok((moved, json!({})))
}

fn exec_undo(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let changed = session.undo().is_some();
    Ok((changed, json!({ "undone": changed })))
}

fn exec_redo(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let changed = session.redo().is_some();
    Ok((changed, json!({ "redone": changed })))
}

fn exec_format_painter_toggle(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sticky = opt_bool(map, "sticky")?;
    if session.format_painter().active && sticky.is_none() {
        *session.format_painter_mut() = FormatPainterState::default();
        return Ok((true, json!({ "active": false, "sticky": false })));
    }
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, ordered.start.paragraph_id)
        .ok_or_else(|| CommandError::BadRequest("selection paragraph missing".to_owned()))?;
    let copied_para_props = extract_paragraph_d8_props(para);
    let copied_run_props = super::formatting::extract_run_d8_props_at_offset(
        para,
        session.projected_to_final_caret(
            &story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        ),
    );
    let is_sticky = sticky.unwrap_or(false);
    *session.format_painter_mut() = FormatPainterState {
        active: true,
        sticky: is_sticky,
        copied_run_props,
        copied_para_props,
    };
    Ok((true, json!({ "active": true, "sticky": is_sticky })))
}

fn exec_format_painter_apply(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let painter = session.format_painter().clone();
    if !painter.active {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.noCopiedFormatting"),
        )));
    }
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let mut ops = Vec::new();
    let para_ids = super::formatting::selected_paragraphs(session, &story, &ordered)?;
    for pid in &para_ids {
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: *pid,
            properties: painter.copied_para_props.clone(),
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }
    if is_collapsed {
        ops.push(TreeDocOp::SetParagraphMarkProperties {
            paragraph_id: ordered.start.paragraph_id,
            properties: painter.copied_run_props.clone(),
        });
    } else {
        let ranges = super::formatting::selected_run_ranges(session, &story, &ordered)?;
        for (pid, start, end) in ranges {
            ops.push(TreeDocOp::SetRunProperties {
                paragraph_id: pid,
                start,
                end,
                properties: painter.copied_run_props.clone(),
            });
        }
    }
    if ops.is_empty() {
        return Ok((false, json!({})));
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    if !painter.sticky {
        *session.format_painter_mut() = FormatPainterState::default();
    }
    Ok((true, json!({})))
}

fn exec_ime_start(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    session.begin_ime_composition()?;
    Ok((true, json!({ "active": true })))
}

fn exec_ime_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let text = req_str(map, "text")?;
    let default_cursor = text.encode_utf16().count();
    let cursor_usize = super::opt_usize(map, "cursorUtf16")?.unwrap_or(default_cursor);
    let cursor = u32::try_from(cursor_usize)
        .map_err(|_| CommandError::BadRequest("cursorUtf16 exceeds u32".to_owned()))?;
    let changed = session.update_ime_composition(text, cursor)?.is_some();
    Ok((
        changed,
        json!({ "active": session.ime().active().is_some() }),
    ))
}

fn exec_ime_commit(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let text = opt_str(map, "text")?;
    let changed = session.commit_ime_composition(text)?.is_some();
    Ok((changed, json!({ "active": false })))
}

fn exec_ime_cancel(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let was_active = session.ime().active().is_some();
    session.cancel_ime_composition()?;
    Ok((was_active, json!({ "active": false })))
}

fn parse_delete_unit_word(raw: Option<&str>) -> Result<bool, CommandError> {
    match raw.unwrap_or("char") {
        "char" | "character" | "grapheme" => Ok(false),
        "word" => Ok(true),
        other => Err(CommandError::BadRequest(format!(
            "unsupported delete unit `{other}`"
        ))),
    }
}

fn prev_boundary_utf16(text: &str, utf16_pos: usize, by_word: bool) -> usize {
    let mut acc = 0usize;
    let mut prev = 0usize;
    if by_word {
        for tok in text.split_word_bounds() {
            let next = acc + tok.encode_utf16().count();
            if next >= utf16_pos {
                return prev;
            }
            prev = next;
            acc = next;
        }
        prev
    } else {
        for g in text.graphemes(true) {
            let next = acc + g.encode_utf16().count();
            if next >= utf16_pos {
                return prev;
            }
            prev = next;
            acc = next;
        }
        prev
    }
}

fn next_boundary_utf16(text: &str, utf16_pos: usize, by_word: bool) -> usize {
    let mut acc = 0usize;
    if by_word {
        for tok in text.split_word_bounds() {
            let next = acc + tok.encode_utf16().count();
            if next > utf16_pos {
                return next;
            }
            acc = next;
        }
    } else {
        for g in text.graphemes(true) {
            let next = acc + g.encode_utf16().count();
            if next > utf16_pos {
                return next;
            }
            acc = next;
        }
    }
    text.encode_utf16().count()
}

fn adjacent_sibling_paragraph(
    root: &OoxmlElement,
    target_para: NodeId,
    previous: bool,
) -> Option<NodeId> {
    let mut idx_in_children = None;
    for (i, child) in root.children.iter().enumerate() {
        if let Some(elem) = child.as_element() {
            if elem.id == target_para {
                idx_in_children = Some(i);
                break;
            }
            if let Some(found) = adjacent_sibling_paragraph(elem, target_para, previous) {
                return Some(found);
            }
        }
    }
    let idx = idx_in_children?;
    let adj_idx = if previous {
        idx.checked_sub(1)?
    } else {
        idx.checked_add(1)?
    };
    let adj_elem = root.children.get(adj_idx)?.as_element()?;
    (adj_elem.kind == NodeKind::Paragraph).then_some(adj_elem.id)
}

fn find_created_in_store(
    store: &rocx_store::TreePackageStore,
    story: &StoryScope,
    created: &[NodeId],
    split_para: NodeId,
) -> NodeId {
    if let Some(part) = story_part(store.package(), story) {
        for &cid in created {
            if let Some(elem) = find_element_in_part(part, cid)
                && elem.kind == NodeKind::Paragraph
            {
                return cid;
            }
        }
        return find_paragraph_after_in_store(store, story, split_para);
    }
    split_para
}

fn find_paragraph_after_in_store(
    store: &rocx_store::TreePackageStore,
    story: &StoryScope,
    split_para: NodeId,
) -> NodeId {
    if let Some(part) = story_part(store.package(), story) {
        let paras = collect_story_paragraphs(part);
        if let Some(pos) = paras.iter().position(|&id| id == split_para)
            && let Some(&next) = paras.get(pos + 1)
        {
            return next;
        }
    }
    split_para
}

fn extract_paragraph_d8_props(para: &OoxmlElement) -> Vec<OoxmlProperty> {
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
                || matches!(elem.local_name.as_ref(), "numPr" | "tabs")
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

pub(crate) fn extract_d8_from_rpr(rpr: &OoxmlElement) -> Vec<OoxmlProperty> {
    rpr.children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.namespace != XmlNamespace::Wml
                || !ACCEPTED_RUN_PROPERTIES.contains(&elem.local_name.as_ref())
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

fn parse_symbol_codepoint(raw: &Value) -> Result<String, CommandError> {
    let cp_u64 = match raw {
        Value::Number(n) => n.as_u64().ok_or_else(|| {
            CommandError::BadRequest("`codePoint` must be a non-negative Unicode scalar".to_owned())
        })?,
        Value::String(s) => {
            let trimmed = s.trim();
            let hex = trimmed
                .strip_prefix("U+")
                .or_else(|| trimmed.strip_prefix("u+"))
                .or_else(|| trimmed.strip_prefix("0x"))
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            u64::from_str_radix(hex, 16).map_err(|_| {
                CommandError::BadRequest(format!("invalid Unicode codePoint `{trimmed}`"))
            })?
        }
        _ => {
            return Err(CommandError::BadRequest(
                "`codePoint` must be an integer or U+XXXX hex string".to_owned(),
            ));
        }
    };
    let cp_u32 = u32::try_from(cp_u64).map_err(|_| {
        CommandError::BadRequest(format!("codePoint {cp_u64} exceeds Unicode range"))
    })?;
    let ch = char::from_u32(cp_u32).ok_or_else(|| {
        CommandError::BadRequest(format!("invalid Unicode scalar U+{cp_u32:04X}"))
    })?;
    if ch.is_control() {
        return Err(CommandError::BadRequest(
            "control characters cannot be inserted as symbols".to_owned(),
        ));
    }
    let s = ch.to_string();
    if !is_valid_xml_text(&s) {
        return Err(CommandError::BadRequest(
            "symbol contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(s)
}

fn resolve_symbol_text(map: &serde_json::Map<String, Value>) -> Result<String, CommandError> {
    let str_val = match (opt_str(map, "symbol")?, opt_str(map, "text")?) {
        (Some(a), Some(b)) if a != b => {
            return Err(CommandError::BadRequest(
                "conflicting `symbol` and `text` parameters".to_owned(),
            ));
        }
        (Some(a), _) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    if let Some(s) = str_val {
        if s.is_empty() || s.len() > 64 || s.chars().count() > 16 {
            return Err(CommandError::BadRequest(
                "`symbol` must be 1..=16 characters (<= 64 bytes)".to_owned(),
            ));
        }
        if s.chars().any(char::is_control) || !is_valid_xml_text(s) {
            return Err(CommandError::BadRequest(
                "`symbol` contains control or invalid XML 1.0 characters".to_owned(),
            ));
        }
        return Ok(s.to_owned());
    }
    if let Some(raw_cp) = map.get("codePoint").filter(|v| !v.is_null()) {
        return parse_symbol_codepoint(raw_cp);
    }
    Err(CommandError::BadRequest(
        "insert.symbol requires `symbol` or `codePoint`".to_owned(),
    ))
}

fn exec_insert_symbol(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["symbol", "text", "codePoint", "font", "replaceSelection"],
    )?;
    let symbol = resolve_symbol_text(map)?;
    let replace_selection = opt_bool(map, "replaceSelection")?.unwrap_or(true);
    let font_prop = match opt_str(map, "font")? {
        None => None,
        Some(f) => {
            let trimmed = f.trim();
            if trimmed.is_empty() || trimmed.len() > 256 || !is_xml_safe(trimmed) {
                return Err(CommandError::BadRequest(
                    "invalid symbol font family name".to_owned(),
                ));
            }
            Some(OoxmlProperty::with_attrs(
                "rFonts",
                [
                    ("ascii", trimmed),
                    ("hAnsi", trimmed),
                    ("cs", trimmed),
                    ("eastAsia", trimmed),
                ],
            ))
        }
    };
    let (_, next_proj) =
        insert_text_with_optional_props(session, &symbol, replace_selection, font_prop)?;
    Ok((true, json!({ "symbol": symbol, "utf16Offset": next_proj })))
}

enum GoToSelector {
    Absolute(usize),
    Relative(isize),
    Name(String),
}

fn parse_goto_direction(dir: &str) -> Result<GoToSelector, CommandError> {
    match dir {
        "next" => Ok(GoToSelector::Relative(1)),
        "prev" | "previous" => Ok(GoToSelector::Relative(-1)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported goTo direction `{other}`"
        ))),
    }
}

fn parse_goto_value(val: &Value, is_bookmark: bool) -> Result<GoToSelector, CommandError> {
    if let Some(n) = val.as_i64() {
        if n <= 0 {
            return Err(CommandError::BadRequest(format!(
                "goTo target number {n} must be >= 1"
            )));
        }
        return usize::try_from(n)
            .map(GoToSelector::Absolute)
            .map_err(|_| CommandError::BadRequest("goTo target number overflow".to_owned()));
    }
    let Some(raw) = val.as_str() else {
        return Err(CommandError::BadRequest(
            "`value` must be a string or positive integer".to_owned(),
        ));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(
            "goTo `value` must not be empty".to_owned(),
        ));
    }
    if is_bookmark {
        let bm = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        if bm.is_empty() {
            return Err(CommandError::BadRequest(
                "bookmark name must not be empty".to_owned(),
            ));
        }
        return Ok(GoToSelector::Name(bm.to_owned()));
    }
    if trimmed.starts_with('+') || trimmed.starts_with('-') {
        let delta = trimmed.parse::<isize>().map_err(|_| {
            CommandError::BadRequest(format!("invalid relative goTo offset `{trimmed}`"))
        })?;
        return Ok(GoToSelector::Relative(delta));
    }
    let n = trimmed
        .parse::<usize>()
        .map_err(|_| CommandError::BadRequest(format!("invalid goTo target number `{trimmed}`")))?;
    if n == 0 {
        return Err(CommandError::BadRequest(
            "goTo target number must be >= 1".to_owned(),
        ));
    }
    Ok(GoToSelector::Absolute(n))
}

fn parse_goto_selector(
    map: &serde_json::Map<String, Value>,
    is_bookmark: bool,
) -> Result<GoToSelector, CommandError> {
    if let Some(name) = opt_str(map, "name")? {
        let trimmed = name.trim().strip_prefix('#').unwrap_or(name.trim());
        if trimmed.is_empty() {
            return Err(CommandError::BadRequest(
                "goTo `name` must not be empty".to_owned(),
            ));
        }
        return Ok(GoToSelector::Name(trimmed.to_owned()));
    }
    if let Some(val) = map.get("value").filter(|v| !v.is_null()) {
        return parse_goto_value(val, is_bookmark);
    }
    if let Some(dir) = opt_str(map, "direction")? {
        return parse_goto_direction(dir);
    }
    Ok(GoToSelector::Relative(1))
}

fn first_paragraph_in_blocks(blocks: &[BlockBox]) -> Option<NodeId> {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => return Some(p.paragraph_id),
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(pid) = first_paragraph_in_blocks(&cell.blocks) {
                            return Some(pid);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn collect_layout_lines(blocks: &[BlockBox], out: &mut Vec<(NodeId, u32)>) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                if p.lines.is_empty() {
                    out.push((p.paragraph_id, 0));
                } else {
                    for line in p.lines.iter() {
                        out.push((p.paragraph_id, line.utf16_start));
                    }
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_layout_lines(&cell.blocks, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_heading_paragraphs(session: &EditorSession) -> Vec<NodeId> {
    let pkg = session.package();
    let body_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let cascade = build_cascade(session);
    let mut headings = Vec::new();
    for &pid in body_idx.paragraphs() {
        let Some(para) = find_element_in_part(body_part, pid) else {
            continue;
        };
        let resolved = resolve_para_with_cascade(&cascade, para);
        if resolved.outline_level.is_some_and(|lvl| lvl <= 8) {
            headings.push(pid);
        }
    }
    headings
}

fn step_relative_index(current_idx: usize, len: usize, delta: isize) -> usize {
    if delta >= 0 {
        current_idx
            .saturating_add(delta.cast_unsigned())
            .min(len.saturating_sub(1))
    } else {
        current_idx.saturating_sub(delta.unsigned_abs())
    }
}

fn resolve_relative_ordered_target(
    targets: &[NodeId],
    body_idx: &rocx_store::PartIndex,
    focus_pid: NodeId,
    delta: isize,
) -> NodeId {
    let mut ordered: Vec<(usize, NodeId)> = targets
        .iter()
        .copied()
        .map(|pid| (body_idx.paragraph_ordinal(pid).unwrap_or(0), pid))
        .collect();
    ordered.sort_by_key(|&(ord, _)| ord);
    let focus_ord = body_idx.paragraph_ordinal(focus_pid).unwrap_or(0);
    let last_idx = ordered.len().saturating_sub(1);
    let idx = if delta > 0 {
        let step = delta.cast_unsigned() - 1;
        ordered
            .iter()
            .position(|&(ord, _)| ord > focus_ord)
            .map_or(last_idx, |next_idx| {
                next_idx.saturating_add(step).min(last_idx)
            })
    } else if delta < 0 {
        let step = delta.unsigned_abs() - 1;
        ordered
            .iter()
            .rposition(|&(ord, _)| ord < focus_ord)
            .map_or(0, |prev_idx| prev_idx.saturating_sub(step))
    } else {
        ordered
            .iter()
            .position(|&(ord, _)| ord >= focus_ord)
            .unwrap_or(last_idx)
    };
    ordered[idx].1
}

fn resolve_ordered_target(
    targets: &[NodeId],
    body_idx: &rocx_store::PartIndex,
    focus_pid: NodeId,
    selector: &GoToSelector,
    kind_label: &str,
) -> Result<NodeId, CommandError> {
    if targets.is_empty() {
        return Err(CommandError::BadRequest(format!(
            "document has no {kind_label} targets"
        )));
    }
    match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > targets.len() {
                return Err(CommandError::BadRequest(format!(
                    "{kind_label} {n} out of range (1..={})",
                    targets.len()
                )));
            }
            Ok(targets[*n - 1])
        }
        GoToSelector::Relative(delta) => Ok(resolve_relative_ordered_target(
            targets, body_idx, focus_pid, *delta,
        )),
        GoToSelector::Name(_) => Err(CommandError::BadRequest(format!(
            "named lookup is not supported for `{kind_label}`"
        ))),
    }
}

fn resolve_goto_page(
    session: &mut EditorSession,
    selector: &GoToSelector,
) -> Result<(NodeId, u32), CommandError> {
    let focus = session.selection().focus();
    let fallback_pid = session
        .store()
        .body()
        .index()
        .paragraphs()
        .first()
        .copied()
        .ok_or_else(|| CommandError::BadRequest("document has no paragraphs".to_owned()))?;
    let layout = session.ensure_layout()?;
    if layout.pages.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no laid-out pages".to_owned(),
        ));
    }
    let cur_page = caret_at(layout, &focus).map_or(0, |c| c.page_index);
    let page_idx = match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > layout.pages.len() {
                return Err(CommandError::BadRequest(format!(
                    "page {n} out of range (1..={})",
                    layout.pages.len()
                )));
            }
            *n - 1
        }
        GoToSelector::Relative(delta) => step_relative_index(cur_page, layout.pages.len(), *delta),
        GoToSelector::Name(_) => {
            return Err(CommandError::BadRequest(
                "named lookup is not supported for `page`".to_owned(),
            ));
        }
    };
    let page = &layout.pages[page_idx];
    let pid = page
        .columns
        .iter()
        .find_map(|c| first_paragraph_in_blocks(&c.blocks))
        .unwrap_or(fallback_pid);
    Ok((pid, 0))
}

fn resolve_goto_line(
    session: &mut EditorSession,
    selector: &GoToSelector,
) -> Result<(NodeId, u32), CommandError> {
    let focus = session.selection().focus();
    let layout = session.ensure_layout()?;
    let mut lines = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_layout_lines(&col.blocks, &mut lines);
        }
    }
    if lines.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no laid-out lines".to_owned(),
        ));
    }
    let idx = match selector {
        GoToSelector::Absolute(n) => {
            if *n == 0 || *n > lines.len() {
                return Err(CommandError::BadRequest(format!(
                    "line {n} out of range (1..={})",
                    lines.len()
                )));
            }
            *n - 1
        }
        GoToSelector::Relative(delta) => {
            let cur = lines
                .iter()
                .rposition(|&(pid, off)| pid == focus.paragraph_id && off <= focus.utf16_offset)
                .unwrap_or(0);
            step_relative_index(cur, lines.len(), *delta)
        }
        GoToSelector::Name(_) => {
            return Err(CommandError::BadRequest(
                "named lookup is not supported for `line`".to_owned(),
            ));
        }
    };
    Ok(lines[idx])
}

fn resolve_goto_bookmark(
    session: &EditorSession,
    selector: &GoToSelector,
    focus_pid: NodeId,
) -> Result<NodeId, CommandError> {
    let inv = collect_document_object_inventory(session);
    if inv.bookmarks.is_empty() {
        return Err(CommandError::BadRequest(
            "document has no bookmarks".to_owned(),
        ));
    }
    let fallback_pid = session.store().body().index().paragraphs().first().copied();
    if let GoToSelector::Name(name) = selector {
        let found = inv
            .bookmarks
            .iter()
            .find(|b| b.name == *name)
            .or_else(|| {
                inv.bookmarks
                    .iter()
                    .find(|b| b.name.eq_ignore_ascii_case(name))
            })
            .ok_or_else(|| CommandError::BadRequest(format!("bookmark `{name}` not found")))?;
        return found.paragraph_id.or(fallback_pid).ok_or_else(|| {
            CommandError::BadRequest(format!("bookmark `{name}` has no target paragraph"))
        });
    }
    let targets: Vec<NodeId> = inv
        .bookmarks
        .iter()
        .filter_map(|b| b.paragraph_id.or(fallback_pid))
        .collect();
    resolve_ordered_target(
        &targets,
        session.store().body().index(),
        focus_pid,
        selector,
        "bookmark",
    )
}

fn resolve_goto_inventory_target(
    session: &EditorSession,
    kind: &str,
    selector: &GoToSelector,
    focus_pid: NodeId,
) -> Result<NodeId, CommandError> {
    let inv = collect_document_object_inventory(session);
    let targets: Vec<NodeId> = match kind {
        "section" => inv.sections.iter().filter_map(|s| s.paragraph_id).collect(),
        "table" => inv.tables.iter().filter_map(|t| t.paragraph_id).collect(),
        "graphic" | "image" => inv.images.iter().filter_map(|i| i.paragraph_id).collect(),
        "comment" => inv.comments.iter().filter_map(|c| c.paragraph_id).collect(),
        "footnote" => inv
            .footnotes
            .iter()
            .filter_map(|f| f.ref_paragraph_id.or(f.paragraph_id))
            .collect(),
        "endnote" => inv
            .endnotes
            .iter()
            .filter_map(|e| e.ref_paragraph_id.or(e.paragraph_id))
            .collect(),
        "hyperlink" => inv.hyperlinks.iter().map(|h| h.paragraph_id).collect(),
        "field" => inv.fields.iter().map(|f| f.paragraph_id).collect(),
        "heading" => collect_heading_paragraphs(session),
        "paragraph" => session.store().body().index().paragraphs().to_vec(),
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported goTo kind `{other}`"
            )));
        }
    };
    resolve_ordered_target(
        &targets,
        session.store().body().index(),
        focus_pid,
        selector,
        kind,
    )
}

fn resolve_goto_kind(map: &serde_json::Map<String, Value>) -> Result<&str, CommandError> {
    match (opt_str(map, "kind")?, opt_str(map, "target")?) {
        (Some(a), Some(b)) if a != b => Err(CommandError::BadRequest(
            "conflicting `kind` and `target` parameters".to_owned(),
        )),
        (Some(a), _) | (None, Some(a)) => Ok(a),
        (None, None) => Err(CommandError::BadRequest(
            "nav.goTo requires `kind` or `paragraphId`".to_owned(),
        )),
    }
}

fn exec_nav_go_to(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "kind",
            "target",
            "value",
            "direction",
            "name",
            "nodeId",
            "paragraphId",
            "utf16Offset",
        ],
    )?;

    let body_part_id = session.package().main_part_id().clone();
    let focus_pid = session.selection().focus().paragraph_id;

    let (kind_out, target_pid, target_off) = if let Some(pid_u64) = opt_u64(map, "paragraphId")? {
        let pid = NodeId(pid_u64);
        if session
            .store()
            .body()
            .index()
            .paragraph_ordinal(pid)
            .is_none()
        {
            return Err(CommandError::BadRequest(format!(
                "paragraphId {pid_u64} not found in body"
            )));
        }
        let body_part = session.package().main_part();
        let text = find_element_in_part(body_part, pid)
            .map(project_final_paragraph_text)
            .unwrap_or_default();
        let raw_off = opt_u32(map, "utf16Offset")?.unwrap_or(0);
        let clamped = DocumentSelection::clamp_utf16_to_valid_boundary(&text, raw_off);
        let kind_label = opt_str(map, "kind")?.unwrap_or("paragraph");
        (kind_label, pid, clamped)
    } else {
        let kind = resolve_goto_kind(map)?;
        let selector = parse_goto_selector(map, kind == "bookmark")?;
        let (pid, off) = match kind {
            "page" => resolve_goto_page(session, &selector)?,
            "line" => resolve_goto_line(session, &selector)?,
            "bookmark" => (resolve_goto_bookmark(session, &selector, focus_pid)?, 0),
            _ => (
                resolve_goto_inventory_target(session, kind, &selector, focus_pid)?,
                0,
            ),
        };
        (kind, pid, off)
    };

    let caret = CaretPosition {
        part_id: body_part_id,
        paragraph_id: target_pid,
        utf16_offset: target_off,
    };
    session.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        caret.clone(),
    ))?;
    let page_index = session
        .ensure_layout()
        .ok()
        .and_then(|l| caret_at(l, &caret).map(|c| c.page_index));

    Ok((
        false,
        json!({
            "kind": kind_out,
            "paragraphId": target_pid.0,
            "utf16Offset": target_off,
            "pageIndex": page_index,
        }),
    ))
}

#[cfg(test)]
mod tests;
