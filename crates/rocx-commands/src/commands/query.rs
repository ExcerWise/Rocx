//! Bounded read-only document inspection and selection commands (`doc.*`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId, PartId};
use rocx_layout::{
    BlockBox, CaretPosition, CompatibilityProfile, DocumentLayout, NumberFormat, NumberingResolver,
    ResolvedParagraphStyle, RgbColor, StyleCascade, UnderlineStyle,
};
use rocx_store::{
    NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartIndex,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, StoryScope,
    TargetMode, XmlNamespace, list_comments, list_styles, project_final_paragraph_text,
    read_app_properties_summary, read_core_properties, read_custom_properties,
    read_drawing_decorative, read_first_section_page_number_start, resolve_internal_target,
};
use serde_json::{Map, Value, json};

use super::formatting::build_cascade;
use super::io_ops::core_properties_to_json;
use super::review::markup_mode_str;
use super::{
    CanExecuteState, RegisteredCommand, builtin_registry, enabled_state, obj_or_empty, opt_bool,
    opt_node_id, opt_str, opt_u64, opt_usize, register_cmd, reject_unknown_keys, req_str,
};
use crate::error::CommandError;
use crate::limits::{
    DEFAULT_QUERY_OUTLINE_ENTRIES, DEFAULT_QUERY_PARAGRAPHS, DEFAULT_QUERY_TABLE_CELLS,
    DEFAULT_QUERY_TABLES, DEFAULT_QUERY_TEXT_CHARS, MAX_QUERY_OUTLINE_ENTRIES,
    MAX_QUERY_PARAGRAPHS, MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS, MAX_QUERY_TABLES,
    MAX_QUERY_TEXT_CHARS, MAX_SELECTED_TEXT_CHARS,
};
use crate::markup_map::{
    BlockDelContext, block_del_context_indexed, elem_is_del, elem_is_ins, elem_is_move_from,
    elem_is_move_to, find_element_with_index, is_container_elem, leaf_char_atom,
    project_paragraph_text_in_context, should_suppress_elem,
};
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

const MAX_WALK_DEPTH: usize = 256;
const MAX_INLINE_DEPTH: usize = 32;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    for (id, exec) in [
        ("doc.getText", exec_doc_get_text as super::ExecFn),
        ("doc.getParagraphs", exec_doc_get_paragraphs),
        ("doc.getTables", exec_doc_get_tables),
        ("doc.getOutline", exec_doc_get_outline),
        ("doc.getSelection", exec_doc_get_selection),
        ("doc.getProperties", exec_doc_get_properties),
        ("doc.setSelection", exec_doc_set_selection),
        ("doc.listCommands", exec_doc_list_commands),
        ("doc.listObjects", exec_doc_list_objects),
        (
            "doc.crossReferenceTargets",
            exec_doc_cross_reference_targets,
        ),
        ("font.capabilities", exec_font_capabilities),
    ] {
        register_cmd(entries, id, false, false, can_always, exec);
    }
}

fn can_always(_session: &EditorSession) -> CanExecuteState {
    enabled_state(false)
}

#[derive(Clone, Copy)]
struct QueryProjCtx<'a> {
    part: &'a OoxmlPart,
    index: &'a PartIndex,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
}

struct RunCollectCtx<'a> {
    cascade: &'a StyleCascade,
    para_style: &'a ResolvedParagraphStyle,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
}

fn parse_opt_story_scope(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<StoryScope>, CommandError> {
    let Some(raw) = map.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<StoryScope>(raw.clone())
        .map(Some)
        .map_err(|err| CommandError::BadRequest(format!("invalid `{key}`: {err}")))
}

fn resolve_story<'a>(
    session: &'a EditorSession,
    scope: &StoryScope,
) -> Result<(PartId, &'a OoxmlPart, Cow<'a, PartIndex>), CommandError> {
    let pkg = session.package();
    let part_id = resolve_validated_story_part_id(pkg, scope)?;
    let part = pkg
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("story part `{part_id}` not found")))?;
    let index = match session.store().open_story(scope) {
        Some(story_store) if story_store.target_part_id() == &part_id => {
            Cow::Borrowed(story_store.index())
        }
        _ => Cow::Owned(PartIndex::build(part)),
    };
    Ok((part_id, part, index))
}

fn resolve_validated_story_part_id(
    pkg: &OoxmlPackage,
    scope: &StoryScope,
) -> Result<PartId, CommandError> {
    let main_id = pkg.main_part_id();
    match scope {
        StoryScope::Body => Ok(main_id.clone()),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(main_id), rel_id)
                .ok_or_else(|| {
                    CommandError::BadRequest(format!(
                        "unknown header/footer relationship `{rel_id}`"
                    ))
                })?;
            if rel.target_mode != TargetMode::Internal
                || (rel.rel_type != REL_TYPE_HEADER && rel.rel_type != REL_TYPE_FOOTER)
            {
                return Err(CommandError::BadRequest(format!(
                    "relationship `{rel_id}` is not a header or footer story"
                )));
            }
            resolve_internal_target(Some(main_id), &rel.raw_target)
                .map_err(|err| CommandError::BadRequest(format!("invalid story target: {err}")))
        }
        StoryScope::NotesPart { note_kind } => {
            let expected_rel = match note_kind {
                NoteKind::Footnote => REL_TYPE_FOOTNOTES,
                NoteKind::Endnote => REL_TYPE_ENDNOTES,
            };
            if let Some(rel) = pkg
                .relationships()
                .find_by_type(Some(main_id), expected_rel)
                && rel.target_mode == TargetMode::Internal
                && let Some(target) = &rel.resolved_target
                && pkg.part(target).is_some()
            {
                return Ok(target.clone());
            }
            let fallback = match note_kind {
                NoteKind::Footnote => "word/footnotes.xml",
                NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(fallback)
                .map_err(|err| CommandError::BadRequest(format!("invalid notes part: {err}")))
        }
        StoryScope::Comments => PartId::new("word/comments.xml")
            .map_err(|err| CommandError::BadRequest(format!("invalid comments part: {err}"))),
    }
}

const QUERY_ENVELOPE_RESERVE_BYTES: usize = 256;
const TEXT_ENVELOPE_RESERVE_BYTES: usize = 512;

fn exec_doc_get_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["story", "maxChars"])?;
    let story = parse_opt_story_scope(map, "story")?.unwrap_or(StoryScope::Body);
    let max_chars = opt_usize(map, "maxChars")?
        .unwrap_or(DEFAULT_QUERY_TEXT_CHARS)
        .min(MAX_QUERY_TEXT_CHARS);

    let (_, part, index) = resolve_story(session, &story)?;
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut text = String::new();
    let mut total_chars = 0usize;
    let mut emitted_any = false;
    let mut cap = TextCapState::new(
        max_chars,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );

    for &pid in index.paragraphs() {
        let ctx = block_del_context_indexed(part, &index, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(part, &index, pid) else {
            continue;
        };
        if emitted_any {
            total_chars = total_chars.saturating_add(1);
            append_newline_capped(&mut text, &mut cap);
        }
        emitted_any = true;
        let para_text = project_paragraph_text_in_context(para, mode, filter, ctx);
        total_chars = total_chars.saturating_add(para_text.chars().count());
        if !cap.truncated {
            append_capped_text(&mut text, &para_text, &mut cap);
        }
    }

    Ok((
        false,
        json!({
            "text": text,
            "totalChars": total_chars,
            "returnedChars": cap.chars,
            "truncated": cap.truncated,
            "markupMode": markup_mode_str(mode),
        }),
    ))
}

fn exec_doc_get_paragraphs(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["story", "offset", "limit", "includeRuns"])?;
    let story = parse_opt_story_scope(map, "story")?.unwrap_or(StoryScope::Body);
    let offset = opt_usize(map, "offset")?.unwrap_or(0);
    let limit = opt_usize(map, "limit")?
        .unwrap_or(DEFAULT_QUERY_PARAGRAPHS)
        .min(MAX_QUERY_PARAGRAPHS);
    let include_runs = opt_bool(map, "includeRuns")?.unwrap_or(false);

    let (_, part, index) = resolve_story(session, &story)?;
    let all_paras = index.paragraphs();
    let total_paragraphs = all_paras.len();
    let start = offset.min(total_paragraphs);
    let end = start.saturating_add(limit).min(total_paragraphs);
    let mut truncated = end < total_paragraphs;
    if start >= end {
        return Ok((
            false,
            json!({
                "paragraphs": [],
                "totalParagraphs": total_paragraphs,
                "offset": offset,
                "limit": limit,
                "truncated": truncated,
            }),
        ));
    }

    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let cascade = build_cascade(session);
    let heading_fallbacks = build_style_heading_fallbacks(session.package());

    let mut paragraphs = Vec::with_capacity(end.saturating_sub(start));
    let mut used_bytes = QUERY_ENVELOPE_RESERVE_BYTES;
    for (local_i, &pid) in all_paras[start..end].iter().enumerate() {
        let Some(para) = find_element_with_index(part, &index, pid) else {
            continue;
        };
        let ctx = block_del_context_indexed(part, &index, pid, mode, filter);
        let raw_text = project_paragraph_text_in_context(para, mode, filter, ctx);
        let mut item = build_paragraph_item_json(
            para,
            start + local_i,
            &raw_text,
            ParagraphBuildCtx {
                cascade: &cascade,
                heading_fallbacks: &heading_fallbacks,
                mode,
                filter,
                del_ctx: ctx,
                include_runs,
            },
        );
        let sep = usize::from(!paragraphs.is_empty());
        let item_bytes = serialized_json_bytes(&item).saturating_add(sep);
        if used_bytes.saturating_add(item_bytes) > MAX_QUERY_RESPONSE_BYTES {
            truncated = true;
            if paragraphs.is_empty() {
                let remaining = MAX_QUERY_RESPONSE_BYTES.saturating_sub(used_bytes);
                truncate_single_paragraph_item(&mut item, &raw_text, include_runs, remaining);
                paragraphs.push(item);
            }
            break;
        }
        used_bytes = used_bytes.saturating_add(item_bytes);
        paragraphs.push(item);
    }

    Ok((
        false,
        json!({
            "paragraphs": paragraphs,
            "totalParagraphs": total_paragraphs,
            "offset": offset,
            "limit": limit,
            "truncated": truncated,
        }),
    ))
}

struct ParagraphBuildCtx<'a> {
    cascade: &'a StyleCascade,
    heading_fallbacks: &'a BTreeMap<String, u8>,
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
    del_ctx: BlockDelContext,
    include_runs: bool,
}

fn build_paragraph_item_json(
    para: &OoxmlElement,
    index: usize,
    raw_text: &str,
    ctx: ParagraphBuildCtx<'_>,
) -> Value {
    if !ctx.del_ctx.visible {
        let mut hidden = json!({
            "index": index,
            "nodeId": para.id.0,
            "visible": false,
            "styleId": Value::Null,
            "headingLevel": Value::Null,
            "listNumId": Value::Null,
            "listLevel": Value::Null,
            "text": "",
            "utf16Len": 0,
        });
        if ctx.include_runs
            && let Value::Object(ref mut obj) = hidden
        {
            obj.insert("runs".to_owned(), Value::Array(Vec::new()));
        }
        return hidden;
    }

    let utf16_len = raw_text.encode_utf16().count();
    let para_style = resolve_para_for_mode(ctx.cascade, para, ctx.mode);
    let heading_level = resolve_paragraph_heading_level(para, &para_style, ctx.heading_fallbacks);
    let mut item = json!({
        "index": index,
        "nodeId": para.id.0,
        "visible": true,
        "styleId": para_style.style_id.as_deref(),
        "headingLevel": heading_level,
        "listNumId": para_style.num_id.as_deref(),
        "listLevel": para_style.ilvl,
        "text": raw_text,
        "utf16Len": utf16_len,
    });
    if ctx.include_runs
        && let Value::Object(ref mut obj) = item
    {
        let run_ctx = RunCollectCtx {
            cascade: ctx.cascade,
            para_style: &para_style,
            mode: ctx.mode,
            filter: ctx.filter,
        };
        obj.insert(
            "runs".to_owned(),
            Value::Array(collect_paragraph_runs(para, &run_ctx, ctx.del_ctx)),
        );
    }
    item
}

fn exec_doc_get_tables(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["offset", "limit", "maxCellsPerTable"])?;
    let offset = opt_usize(map, "offset")?.unwrap_or(0);
    let limit = opt_usize(map, "limit")?
        .unwrap_or(DEFAULT_QUERY_TABLES)
        .min(MAX_QUERY_TABLES);
    let max_cells_per_table = opt_usize(map, "maxCellsPerTable")?
        .unwrap_or(DEFAULT_QUERY_TABLE_CELLS)
        .min(MAX_QUERY_TABLE_CELLS);

    let main_part = session.package().main_part();
    let body_index = session.store().body().index();
    let all_tables = body_index.tables();
    let total_tables = all_tables.len();
    let start = offset.min(total_tables);
    let end = start.saturating_add(limit).min(total_tables);
    let mut truncated = end < total_tables;

    let proj_ctx = QueryProjCtx {
        part: main_part,
        index: body_index,
        mode: session.markup_mode(),
        filter: session.markup_filter(),
    };

    let mut tables = Vec::with_capacity(end.saturating_sub(start));
    let mut budget = TablesBudget {
        remaining_cells: MAX_QUERY_TABLE_CELLS,
        used_bytes: QUERY_ENVELOPE_RESERVE_BYTES,
        per_table_max_cells: max_cells_per_table,
    };
    for (local_i, &tbl_id) in all_tables[start..end].iter().enumerate() {
        let Some(tbl_elem) = find_element_with_index(main_part, body_index, tbl_id) else {
            continue;
        };
        if !append_projected_table(
            &mut tables,
            tbl_elem,
            start + local_i,
            &proj_ctx,
            &mut budget,
        ) {
            truncated = true;
            break;
        }
    }

    Ok((
        false,
        json!({
            "tables": tables,
            "totalTables": total_tables,
            "offset": offset,
            "limit": limit,
            "truncated": truncated,
        }),
    ))
}

fn exec_doc_get_outline(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["maxEntries"])?;
    let max_entries = opt_usize(map, "maxEntries")?
        .unwrap_or(DEFAULT_QUERY_OUTLINE_ENTRIES)
        .min(MAX_QUERY_OUTLINE_ENTRIES);

    let main_part = session.package().main_part();
    let body_index = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let cascade = build_cascade(session);
    let heading_fallbacks = build_style_heading_fallbacks(session.package());

    let mut entries = Vec::new();
    let mut total_entries = 0usize;
    let mut truncated = false;
    let mut used_bytes = QUERY_ENVELOPE_RESERVE_BYTES;
    let mut stopped_adding = false;

    for (p_idx, &pid) in body_index.paragraphs().iter().enumerate() {
        let ctx = block_del_context_indexed(main_part, body_index, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_index, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(&cascade, para, mode);
        let Some(level) = resolve_paragraph_heading_level(para, &para_style, &heading_fallbacks)
        else {
            continue;
        };
        total_entries += 1;
        if stopped_adding || entries.len() >= max_entries {
            truncated = true;
            continue;
        }
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        if push_bounded_outline_entry(&mut entries, p_idx, pid, level, text, &mut used_bytes) {
            truncated = true;
            stopped_adding = true;
        }
    }

    Ok((
        false,
        json!({
            "entries": entries,
            "totalEntries": total_entries,
            "truncated": truncated,
        }),
    ))
}

fn push_bounded_outline_entry(
    entries: &mut Vec<Value>,
    p_idx: usize,
    pid: NodeId,
    level: u8,
    text: String,
    used_bytes: &mut usize,
) -> bool {
    let mut entry = json!({
        "paragraphIndex": p_idx,
        "nodeId": pid.0,
        "level": level,
        "text": text,
    });
    let sep = usize::from(!entries.is_empty());
    let entry_bytes = serialized_json_bytes(&entry).saturating_add(sep);
    if used_bytes.saturating_add(entry_bytes) <= MAX_QUERY_RESPONSE_BYTES {
        *used_bytes = used_bytes.saturating_add(entry_bytes);
        entries.push(entry);
        return false;
    }
    if entries.is_empty() {
        let remaining = MAX_QUERY_RESPONSE_BYTES
            .saturating_sub(*used_bytes)
            .saturating_sub(160);
        if let Value::Object(ref mut obj) = entry
            && let Some(Value::String(s)) = obj.get("text")
        {
            let clipped = truncate_to_json_bytes(s, remaining);
            obj.insert("text".to_owned(), Value::String(clipped));
        }
        *used_bytes = MAX_QUERY_RESPONSE_BYTES;
        entries.push(entry);
    }
    true
}

fn exec_doc_get_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;

    let sel = session.selection();
    let story = sel.story();
    let resolved = resolve_story(session, story).ok();
    let anchor = sel.anchor();
    let focus = sel.focus();

    let anchor_idx = resolved
        .as_ref()
        .and_then(|(_, _, idx)| idx.paragraph_ordinal(anchor.paragraph_id));
    let focus_idx = resolved
        .as_ref()
        .and_then(|(_, _, idx)| idx.paragraph_ordinal(focus.paragraph_id));

    let (selected_text, text_truncated) = match resolved.as_ref() {
        Some((_, part, idx)) => extract_selection_text(session, sel, part, idx),
        None => (String::new(), false),
    };

    Ok((
        false,
        json!({
            "story": story,
            "partId": sel.part_id().as_str(),
            "isCollapsed": sel.is_collapsed(),
            "anchorParagraphId": anchor.paragraph_id.0,
            "anchorParagraphIndex": anchor_idx,
            "anchorOffset": anchor.utf16_offset,
            "focusParagraphId": focus.paragraph_id.0,
            "focusParagraphIndex": focus_idx,
            "focusOffset": focus.utf16_offset,
            "selectedText": selected_text,
            "textTruncated": text_truncated,
        }),
    ))
}

fn exec_doc_set_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "story",
            "paragraphIndex",
            "nodeId",
            "anchorOffset",
            "focusParagraphIndex",
            "focusNodeId",
            "focusOffset",
        ],
    )?;

    let anchor_para_idx_arg = opt_usize(map, "paragraphIndex")?;
    let anchor_node_id_arg = opt_node_id(map, "nodeId")?;
    if anchor_para_idx_arg.is_some() && anchor_node_id_arg.is_some() {
        return Err(CommandError::BadRequest(
            "`paragraphIndex` and `nodeId` are mutually exclusive".to_owned(),
        ));
    }

    let focus_para_idx_arg = opt_usize(map, "focusParagraphIndex")?;
    let focus_node_id_arg = opt_node_id(map, "focusNodeId")?;
    if focus_para_idx_arg.is_some() && focus_node_id_arg.is_some() {
        return Err(CommandError::BadRequest(
            "`focusParagraphIndex` and `focusNodeId` are mutually exclusive".to_owned(),
        ));
    }

    let raw_anchor_off = opt_u64(map, "anchorOffset")?
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
        .unwrap_or(0);
    let raw_focus_off_opt =
        opt_u64(map, "focusOffset")?.map(|v| u32::try_from(v).unwrap_or(u32::MAX));

    let story =
        parse_opt_story_scope(map, "story")?.unwrap_or_else(|| session.selection().story().clone());
    let (part_id, next_sel) = {
        let (part_id, part, index) = resolve_story(session, &story)?;
        let paras = index.paragraphs();
        if paras.is_empty() {
            return Err(CommandError::BadRequest(
                "target story contains no paragraphs".to_owned(),
            ));
        }

        let current_anchor = session.selection().anchor().paragraph_id;
        let same_story = &story == session.selection().story();
        let default_anchor_pid = if same_story && index.paragraph_ordinal(current_anchor).is_some()
        {
            current_anchor
        } else {
            paras[0]
        };

        let proj_ctx = QueryProjCtx {
            part,
            index: &index,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
        };
        let anchor_pid = resolve_target_paragraph_id(
            &index,
            anchor_para_idx_arg,
            anchor_node_id_arg,
            default_anchor_pid,
        )?;
        let anchor_off = clamp_paragraph_utf16_offset(&proj_ctx, anchor_pid, raw_anchor_off);

        let (focus_pid, focus_off) = if focus_para_idx_arg.is_some() || focus_node_id_arg.is_some()
        {
            let f_pid = resolve_target_paragraph_id(
                &index,
                focus_para_idx_arg,
                focus_node_id_arg,
                anchor_pid,
            )?;
            let f_off =
                clamp_paragraph_utf16_offset(&proj_ctx, f_pid, raw_focus_off_opt.unwrap_or(0));
            (f_pid, f_off)
        } else if let Some(raw_focus_off) = raw_focus_off_opt {
            let f_off = clamp_paragraph_utf16_offset(&proj_ctx, anchor_pid, raw_focus_off);
            (anchor_pid, f_off)
        } else {
            (anchor_pid, anchor_off)
        };

        let sel = DocumentSelection::new(
            story.clone(),
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: anchor_pid,
                utf16_offset: anchor_off,
            },
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: focus_pid,
                utf16_offset: focus_off,
            },
        )?;
        (part_id, sel)
    };

    let before = session.selection().clone();
    session.set_selection(next_sel)?;
    let after = session.selection();
    let changed = after != &before;

    let (_, _, final_index) = resolve_story(session, &story)?;
    let anchor_pos = after.anchor();
    let focus_pos = after.focus();
    let anchor_index = final_index.paragraph_ordinal(anchor_pos.paragraph_id);
    let focus_index = final_index.paragraph_ordinal(focus_pos.paragraph_id);

    Ok((
        changed,
        json!({
            "isCollapsed": after.is_collapsed(),
            "story": after.story(),
            "partId": part_id.as_str(),
            "anchorParagraphId": anchor_pos.paragraph_id.0,
            "anchorParagraphIndex": anchor_index,
            "anchorOffset": anchor_pos.utf16_offset,
            "focusParagraphId": focus_pos.paragraph_id.0,
            "focusParagraphIndex": focus_index,
            "focusOffset": focus_pos.utf16_offset,
        }),
    ))
}

fn exec_doc_list_commands(
    _session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["prefix"])?;
    let prefix = opt_str(map, "prefix")?;

    let commands: Vec<Value> = builtin_registry()
        .iter_meta()
        .filter(|meta| prefix.is_none_or(|p| meta.id.starts_with(p)))
        .map(|meta| {
            json!({
                "id": meta.id,
                "mutatesDocument": meta.mutates_document,
                "blocksUnderTrackRevisions": meta.blocks_under_track_revisions,
            })
        })
        .collect();
    let total = commands.len();

    Ok((
        false,
        json!({
            "commands": commands,
            "total": total,
        }),
    ))
}

fn exec_font_capabilities(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["family"])?;
    let family = req_str(map, "family")?.trim();
    if family.is_empty() {
        return Err(CommandError::BadRequest(
            "missing required non-empty `family` string".to_owned(),
        ));
    }
    let caps = session.fonts().inspect_font_capabilities(family);
    let data = serde_json::to_value(caps)
        .map_err(|e| CommandError::BadRequest(format!("serialize font capabilities: {e}")))?;
    Ok((false, data))
}

fn resolve_target_paragraph_id(
    index: &PartIndex,
    para_idx: Option<usize>,
    node_id: Option<NodeId>,
    default_pid: NodeId,
) -> Result<NodeId, CommandError> {
    if let Some(idx) = para_idx {
        return index.paragraphs().get(idx).copied().ok_or_else(|| {
            CommandError::BadRequest(format!(
                "paragraphIndex {idx} out of range (0..{})",
                index.paragraphs().len()
            ))
        });
    }
    if let Some(nid) = node_id {
        if index.paragraph_ordinal(nid).is_some() {
            return Ok(nid);
        }
        return Err(CommandError::BadRequest(format!(
            "paragraph nodeId {} not found in story",
            nid.0
        )));
    }
    Ok(default_pid)
}

fn clamp_paragraph_utf16_offset(ctx: &QueryProjCtx<'_>, pid: NodeId, raw_offset: u32) -> u32 {
    let Some(para) = find_element_with_index(ctx.part, ctx.index, pid) else {
        return 0;
    };
    let del_ctx = block_del_context_indexed(ctx.part, ctx.index, pid, ctx.mode, ctx.filter);
    let text = project_paragraph_text_in_context(para, ctx.mode, ctx.filter, del_ctx);
    DocumentSelection::clamp_utf16_to_valid_boundary(&text, raw_offset)
}

struct TextCapState {
    max_chars: usize,
    max_json_bytes: usize,
    chars: usize,
    json_bytes: usize,
    truncated: bool,
}

impl TextCapState {
    fn new(max_chars: usize, max_json_bytes: usize) -> Self {
        Self {
            max_chars,
            max_json_bytes,
            chars: 0,
            json_bytes: 0,
            truncated: false,
        }
    }
}

fn json_escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0C' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

fn serialized_json_bytes(val: &Value) -> usize {
    serde_json::to_vec(val).map_or(usize::MAX, |buf| buf.len())
}

fn truncate_to_json_bytes(text: &str, max_json_bytes: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let ch_bytes = json_escaped_char_len(ch);
        if used.saturating_add(ch_bytes) > max_json_bytes {
            break;
        }
        out.push(ch);
        used = used.saturating_add(ch_bytes);
    }
    out
}

fn append_newline_capped(out: &mut String, cap: &mut TextCapState) -> bool {
    if cap.truncated
        || cap.chars >= cap.max_chars
        || cap.json_bytes.saturating_add(2) > cap.max_json_bytes
    {
        cap.truncated = true;
        return true;
    }
    out.push('\n');
    cap.chars += 1;
    cap.json_bytes += 2;
    false
}

fn append_capped_text(out: &mut String, text: &str, cap: &mut TextCapState) -> bool {
    for ch in text.chars() {
        let ch_bytes = json_escaped_char_len(ch);
        if cap.chars >= cap.max_chars
            || cap.json_bytes.saturating_add(ch_bytes) > cap.max_json_bytes
        {
            cap.truncated = true;
            return true;
        }
        out.push(ch);
        cap.chars += 1;
        cap.json_bytes += ch_bytes;
    }
    false
}

fn truncate_single_paragraph_item(
    item: &mut Value,
    raw_text: &str,
    include_runs: bool,
    budget: usize,
) {
    let Value::Object(obj) = item else {
        return;
    };
    let mut text_budget = budget.saturating_sub(256);
    if include_runs {
        text_budget /= 2;
    }
    obj.insert(
        "text".to_owned(),
        Value::String(truncate_to_json_bytes(raw_text, text_budget)),
    );
    if include_runs {
        clip_runs_array_to_budget(obj, budget);
    }
    while serde_json::to_vec(obj).map_or(true, |v| v.len() > budget) {
        if let Some(Value::Array(runs)) = obj.get_mut("runs")
            && !runs.is_empty()
        {
            runs.pop();
            continue;
        }
        let cur = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if cur.is_empty() {
            break;
        }
        let half = cur.chars().map(json_escaped_char_len).sum::<usize>() / 2;
        obj.insert(
            "text".to_owned(),
            Value::String(truncate_to_json_bytes(&cur, half)),
        );
    }
}

fn clip_runs_array_to_budget(obj: &mut Map<String, Value>, budget: usize) {
    let Some(Value::Array(runs)) = obj.get("runs") else {
        return;
    };
    let text_json_bytes: usize = obj
        .get("text")
        .and_then(Value::as_str)
        .map_or(0, |s| s.chars().map(json_escaped_char_len).sum());
    let mut running = 256usize.saturating_add(text_json_bytes);
    let mut kept = Vec::new();
    for run in runs {
        let run_bytes = serialized_json_bytes(run).saturating_add(usize::from(!kept.is_empty()));
        if running.saturating_add(run_bytes) <= budget {
            running = running.saturating_add(run_bytes);
            kept.push(run.clone());
            continue;
        }
        if kept.is_empty() {
            kept.push(clip_single_run_to_budget(
                run,
                budget.saturating_sub(running),
            ));
        }
        break;
    }
    obj.insert("runs".to_owned(), Value::Array(kept));
}

fn clip_single_run_to_budget(run: &Value, remaining: usize) -> Value {
    let mut cloned = run.clone();
    if let Value::Object(ref mut obj) = cloned {
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let text_budget = remaining.saturating_sub(192);
        obj.insert(
            "text".to_owned(),
            Value::String(truncate_to_json_bytes(&text, text_budget)),
        );
    }
    cloned
}

fn extract_selection_text(
    session: &EditorSession,
    sel: &DocumentSelection,
    part: &OoxmlPart,
    index: &PartIndex,
) -> (String, bool) {
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    if sel.is_caret_collapsed() {
        if !sel.table_cells().is_empty() {
            return extract_cell_selection_text(part, index, sel.table_cells(), mode, filter);
        }
        return (String::new(), false);
    }

    let ordered = session.ordered_selection();
    let Some(start_ord) = index.paragraph_ordinal(ordered.start.paragraph_id) else {
        return (String::new(), false);
    };
    let Some(end_ord) = index.paragraph_ordinal(ordered.end.paragraph_id) else {
        return (String::new(), false);
    };
    let (lo, hi) = if start_ord <= end_ord {
        (start_ord, end_ord)
    } else {
        (end_ord, start_ord)
    };

    let mut out = String::new();
    let mut cap = TextCapState::new(
        MAX_SELECTED_TEXT_CHARS,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );
    let mut emitted_any = false;

    for (ord, &pid) in index.paragraphs()[lo..=hi].iter().enumerate() {
        let abs_ord = lo + ord;
        let del_ctx = block_del_context_indexed(part, index, pid, mode, filter);
        if !del_ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(part, index, pid) else {
            continue;
        };
        if emitted_any && append_newline_capped(&mut out, &mut cap) {
            break;
        }
        emitted_any = true;

        let proj = project_paragraph_text_in_context(para, mode, filter, del_ctx);
        let u16_s = if abs_ord == lo {
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0)
        } else {
            0
        };
        let u16_e = if abs_ord == hi {
            usize::try_from(ordered.end.utf16_offset).unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        let slice = slice_utf16_span(&proj, u16_s, u16_e);
        if append_capped_text(&mut out, slice, &mut cap) {
            break;
        }
    }

    (out, cap.truncated)
}

fn extract_cell_selection_text(
    part: &OoxmlPart,
    index: &PartIndex,
    cell_ids: &[NodeId],
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (String, bool) {
    let proj_ctx = QueryProjCtx {
        part,
        index,
        mode,
        filter,
    };
    let mut out = String::new();
    let mut cap = TextCapState::new(
        MAX_SELECTED_TEXT_CHARS,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );
    let mut emitted_any = false;

    for &cid in cell_ids {
        let Some(cell) = find_element_with_index(part, index, cid) else {
            continue;
        };
        let cell_summary = collect_cell_summary(cell, &proj_ctx, MAX_SELECTED_TEXT_CHARS);
        if emitted_any && append_newline_capped(&mut out, &mut cap) {
            break;
        }
        emitted_any = true;
        if append_capped_text(&mut out, &cell_summary.text, &mut cap) || cell_summary.text_truncated
        {
            cap.truncated = true;
            break;
        }
    }

    (out, cap.truncated)
}

fn slice_utf16_span(text: &str, u16_start: usize, u16_end: usize) -> &str {
    if u16_start >= u16_end || text.is_empty() {
        return "";
    }
    let mut byte_start = text.len();
    let mut byte_end = text.len();
    let mut utf16_pos = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let next_utf16 = utf16_pos.saturating_add(ch.len_utf16());
        if byte_start == text.len() && next_utf16 > u16_start {
            byte_start = byte_idx;
        }
        if utf16_pos >= u16_end {
            byte_end = byte_idx;
            break;
        }
        utf16_pos = next_utf16;
    }
    if byte_start >= byte_end {
        ""
    } else {
        &text[byte_start..byte_end]
    }
}

fn resolve_para_for_mode(
    cascade: &StyleCascade,
    para: &OoxmlElement,
    mode: MarkupViewMode,
) -> ResolvedParagraphStyle {
    let ppr = find_direct_ppr(para);
    let p_style_id = ppr.and_then(|p| {
        p.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("pStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    cascade.resolve_paragraph_for_markup_mode(p_style_id, ppr, None, mode)
}

fn find_direct_ppr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .map(std::ops::Deref::deref)
}

fn build_style_heading_fallbacks(pkg: &OoxmlPackage) -> BTreeMap<String, u8> {
    let mut map = BTreeMap::new();
    for def in list_styles(pkg) {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            map.insert(def.style_id, lvl);
        }
    }
    map
}

fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm
        .strip_prefix("heading")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let n = suffix.parse::<u8>().ok()?;
    (1..=9).contains(&n).then_some(n)
}

fn resolve_paragraph_heading_level(
    para: &OoxmlElement,
    resolved: &ResolvedParagraphStyle,
    style_fallbacks: &BTreeMap<String, u8>,
) -> Option<u8> {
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

fn collect_paragraph_runs(
    para: &OoxmlElement,
    ctx: &RunCollectCtx<'_>,
    block_ctx: BlockDelContext,
) -> Vec<Value> {
    if !block_ctx.visible {
        return Vec::new();
    }
    let mut runs = Vec::new();
    walk_runs_in_nodes(
        &para.children,
        0,
        ctx,
        true,
        block_ctx.allow_del_text,
        &mut runs,
    );
    runs
}

fn walk_runs_in_nodes(
    nodes: &[OoxmlNode],
    depth: usize,
    ctx: &RunCollectCtx<'_>,
    in_proj: bool,
    allow_del: bool,
    out: &mut Vec<Value>,
) {
    if depth > MAX_INLINE_DEPTH || !in_proj {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        walk_run_elem(elem, depth, ctx, allow_del, out);
    }
}

fn walk_run_elem(
    elem: &OoxmlElement,
    depth: usize,
    ctx: &RunCollectCtx<'_>,
    allow_del: bool,
    out: &mut Vec<Value>,
) {
    if depth > MAX_INLINE_DEPTH || elem.is_wml("txbxContent") || should_suppress_elem(elem) {
        return;
    }
    if elem_is_ins(elem) || elem_is_move_to(elem) || elem_is_del(elem) || elem_is_move_from(elem) {
        let is_ins_like = elem_is_ins(elem) || elem_is_move_to(elem);
        let author = elem.wml_attr("author").unwrap_or("");
        let (show, next_allow_del) =
            revision_visibility(ctx.mode, ctx.filter, is_ins_like, author, allow_del);
        if show {
            walk_runs_in_nodes(&elem.children, depth + 1, ctx, true, next_allow_del, out);
        }
        return;
    }
    if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
        let mut text = String::new();
        collect_run_text(&elem.children, 0, allow_del, &mut text);
        if !text.is_empty() {
            out.push(build_run_json(elem, text, ctx));
        }
        return;
    }
    if elem.kind == NodeKind::ContentControl {
        if let Some(content) = elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| {
                c.kind == NodeKind::ContentControlContent
                    || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
            })
        {
            walk_runs_in_nodes(&content.children, depth + 1, ctx, true, allow_del, out);
        }
        return;
    }
    if is_container_elem(elem) {
        walk_runs_in_nodes(&elem.children, depth + 1, ctx, true, allow_del, out);
    } else if let Some(ch) = leaf_char_atom(elem) {
        out.push(run_style_to_json(
            ch.to_string(),
            &ctx.para_style.default_run_style,
        ));
    }
}

fn revision_visibility(
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    is_ins_like: bool,
    author: &str,
    allow_del: bool,
) -> (bool, bool) {
    match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => (is_ins_like, false),
        MarkupViewMode::Original => (!is_ins_like, !is_ins_like),
        MarkupViewMode::AllMarkup => {
            if is_ins_like {
                (true, allow_del)
            } else {
                let visible = filter.show_insertions_deletions && filter.is_author_visible(author);
                (visible, true)
            }
        }
    }
}

fn collect_run_text(nodes: &[OoxmlNode], depth: usize, allow_del: bool, out: &mut String) {
    if depth > MAX_INLINE_DEPTH {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        if elem.is_wml("txbxContent") || should_suppress_elem(elem) {
            continue;
        }
        if elem.kind == NodeKind::DeletedText
            || (elem.kind == NodeKind::Generic && elem.is_wml("delText"))
        {
            if allow_del {
                push_node_text(elem, out);
            }
        } else if elem.kind == NodeKind::Text
            || (elem.kind == NodeKind::Generic && elem.is_wml("t"))
        {
            push_node_text(elem, out);
        } else if let Some(ch) = leaf_char_atom(elem) {
            out.push(ch);
        } else if is_container_elem(elem) {
            collect_run_text(&elem.children, depth + 1, allow_del, out);
        }
    }
}

fn push_node_text(elem: &OoxmlElement, out: &mut String) {
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
}

fn build_run_json(run: &OoxmlElement, text: String, ctx: &RunCollectCtx<'_>) -> Value {
    let rpr = run
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))
        .map(std::ops::Deref::deref);
    let r_style_id = rpr.and_then(|r| {
        r.children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("rStyle")))
            .and_then(|e| e.wml_attr("val"))
    });
    let resolved = ctx.cascade.resolve_run_for_markup_mode(
        &ctx.para_style.default_run_style,
        r_style_id,
        rpr,
        ctx.mode,
    );
    run_style_to_json(text, &resolved)
}

fn run_style_to_json(text: String, style: &rocx_layout::ResolvedRunStyle) -> Value {
    let color = style.color.map(format_rgb_hex);
    json!({
        "text": text,
        "bold": style.is_bold(),
        "italic": style.is_italic(),
        "underline": style.underline != UnderlineStyle::None,
        "strike": style.is_strike(),
        "fontFamily": style.font_family.as_deref(),
        "fontSizePt": f64::from(style.font_size_pt),
        "color": color,
    })
}

fn format_rgb_hex(c: RgbColor) -> String {
    format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

struct CellSummaryAcc {
    paragraph_indices: Vec<usize>,
    text: String,
    emitted_any: bool,
    text_truncated: bool,
}

struct TablesBudget {
    remaining_cells: usize,
    used_bytes: usize,
    per_table_max_cells: usize,
}

struct TableWalkState {
    rows_json: Vec<Value>,
    emitted_in_table: usize,
    table_used_bytes: usize,
    cells_truncated: bool,
    response_capped: bool,
}

fn append_projected_table(
    tables: &mut Vec<Value>,
    tbl: &OoxmlElement,
    index: usize,
    ctx: &QueryProjCtx<'_>,
    budget: &mut TablesBudget,
) -> bool {
    let sep = usize::from(!tables.is_empty());
    let available = MAX_QUERY_RESPONSE_BYTES.saturating_sub(budget.used_bytes.saturating_add(sep));
    if !tables.is_empty() && (budget.remaining_cells == 0 || available <= 160) {
        return false;
    }

    let row_elems: Vec<&OoxmlElement> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
        .map(std::ops::Deref::deref)
        .collect();
    let row_count = row_elems.len();
    let col_count = compute_table_col_count(tbl, &row_elems);

    let mut state = TableWalkState {
        rows_json: Vec::with_capacity(row_count),
        emitted_in_table: 0,
        table_used_bytes: 128,
        cells_truncated: false,
        response_capped: false,
    };
    let is_first_table = tables.is_empty();
    for tr in row_elems {
        collect_table_row_cells(tr, ctx, is_first_table, available, budget, &mut state);
        if state.cells_truncated {
            break;
        }
    }

    if !is_first_table && state.emitted_in_table == 0 && state.response_capped {
        return false;
    }

    let table_val = json!({
        "index": index,
        "nodeId": tbl.id.0,
        "rowCount": row_count,
        "colCount": col_count,
        "rows": state.rows_json,
        "cellsTruncated": state.cells_truncated,
    });
    let actual_bytes = serialized_json_bytes(&table_val).saturating_add(sep);
    if !is_first_table && budget.used_bytes.saturating_add(actual_bytes) > MAX_QUERY_RESPONSE_BYTES
    {
        return false;
    }
    budget.used_bytes = budget.used_bytes.saturating_add(actual_bytes);
    tables.push(table_val);
    !state.response_capped
}

fn collect_table_row_cells(
    tr: &OoxmlElement,
    ctx: &QueryProjCtx<'_>,
    is_first_table: bool,
    available: usize,
    budget: &mut TablesBudget,
    state: &mut TableWalkState,
) {
    let mut row_cells = Vec::new();
    for child in &tr.children {
        let Some(tc) = child
            .as_element()
            .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
        else {
            continue;
        };
        if state.emitted_in_table >= budget.per_table_max_cells || budget.remaining_cells == 0 {
            state.cells_truncated = true;
            if budget.remaining_cells == 0 {
                state.response_capped = true;
            }
            break;
        }
        let cell_summary = collect_cell_summary(tc, ctx, MAX_QUERY_RESPONSE_BYTES);
        let mut cell_val = json!({
            "paragraphIndices": cell_summary.paragraph_indices,
            "text": cell_summary.text,
        });
        let row_open = if row_cells.is_empty() { 3 } else { 0 };
        let cell_sep = usize::from(!row_cells.is_empty());
        let cell_bytes = serialized_json_bytes(&cell_val)
            .saturating_add(cell_sep)
            .saturating_add(row_open);
        if state.table_used_bytes.saturating_add(cell_bytes) > available {
            state.cells_truncated = true;
            state.response_capped = true;
            if is_first_table && state.emitted_in_table == 0 {
                let cell_budget = available
                    .saturating_sub(state.table_used_bytes)
                    .saturating_sub(row_open);
                truncate_single_cell_json(&mut cell_val, cell_budget);
                state.emitted_in_table += 1;
                budget.remaining_cells -= 1;
                row_cells.push(cell_val);
            }
            break;
        }
        state.table_used_bytes = state.table_used_bytes.saturating_add(cell_bytes);
        state.emitted_in_table += 1;
        budget.remaining_cells -= 1;
        row_cells.push(cell_val);
        if cell_summary.text_truncated {
            state.cells_truncated = true;
            state.response_capped = true;
            break;
        }
    }
    if !row_cells.is_empty() {
        state.rows_json.push(Value::Array(row_cells));
    }
}

fn truncate_single_cell_json(cell: &mut Value, budget: usize) {
    let Value::Object(obj) = cell else {
        return;
    };
    let text_budget = budget.saturating_sub(128);
    if let Some(Value::String(s)) = obj.get("text") {
        let clipped = truncate_to_json_bytes(s, text_budget);
        obj.insert("text".to_owned(), Value::String(clipped));
    }
    while serde_json::to_vec(obj).map_or(true, |v| v.len() > budget) {
        if let Some(Value::String(s)) = obj.get("text")
            && !s.is_empty()
        {
            let half = s.chars().map(json_escaped_char_len).sum::<usize>() / 2;
            let clipped = truncate_to_json_bytes(s, half);
            obj.insert("text".to_owned(), Value::String(clipped));
            continue;
        }
        if let Some(Value::Array(indices)) = obj.get_mut("paragraphIndices")
            && !indices.is_empty()
        {
            let new_len = indices.len() / 2;
            indices.truncate(new_len);
            continue;
        }
        break;
    }
}

fn compute_table_col_count(tbl: &OoxmlElement, rows: &[&OoxmlElement]) -> usize {
    let grid_cols = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tblGrid"))
        .map_or(0, |grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("gridCol"))
                .count()
        });
    let max_row_cols = rows
        .iter()
        .map(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                .map(|tc| cell_grid_span(tc))
                .fold(0usize, usize::saturating_add)
        })
        .max()
        .unwrap_or(0);
    grid_cols.max(max_row_cols)
}

fn cell_grid_span(tc: &OoxmlElement) -> usize {
    tc.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .and_then(|tcpr| {
            tcpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("gridSpan"))
        })
        .and_then(|gs| gs.wml_attr("val"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(1, |n| n.max(1))
}

fn collect_cell_summary(
    tc: &OoxmlElement,
    ctx: &QueryProjCtx<'_>,
    max_text_bytes: usize,
) -> CellSummaryAcc {
    let mut acc = CellSummaryAcc {
        paragraph_indices: Vec::new(),
        text: String::new(),
        emitted_any: false,
        text_truncated: false,
    };
    walk_cell_paragraphs(&tc.children, 0, ctx, max_text_bytes, &mut acc);
    acc
}

fn walk_cell_paragraphs(
    nodes: &[OoxmlNode],
    depth: usize,
    ctx: &QueryProjCtx<'_>,
    max_text_bytes: usize,
    acc: &mut CellSummaryAcc,
) {
    if depth > MAX_WALK_DEPTH || acc.text_truncated {
        return;
    }
    for elem in nodes.iter().filter_map(OoxmlNode::as_element) {
        if acc.text_truncated {
            break;
        }
        if elem.kind == NodeKind::Table || elem.is_wml("txbxContent") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph {
            let del_ctx =
                block_del_context_indexed(ctx.part, ctx.index, elem.id, ctx.mode, ctx.filter);
            if del_ctx.visible {
                if let Some(ord) = ctx.index.paragraph_ordinal(elem.id) {
                    acc.paragraph_indices.push(ord);
                }
                if acc.emitted_any {
                    if acc.text.len() < max_text_bytes {
                        acc.text.push('\n');
                    } else {
                        acc.text_truncated = true;
                        break;
                    }
                }
                acc.emitted_any = true;
                let p_text = project_paragraph_text_in_context(elem, ctx.mode, ctx.filter, del_ctx);
                let remaining = max_text_bytes.saturating_sub(acc.text.len());
                if p_text.len() <= remaining {
                    acc.text.push_str(&p_text);
                } else {
                    acc.text
                        .push_str(&truncate_to_json_bytes(&p_text, remaining));
                    acc.text_truncated = true;
                    break;
                }
            }
            continue;
        }
        walk_cell_paragraphs(&elem.children, depth + 1, ctx, max_text_bytes, acc);
    }
}

const DEFAULT_OBJECT_LIMIT: usize = 256;
const MAX_OBJECT_LIMIT: usize = 512;

pub(crate) struct ObjectTableEntry {
    pub node_id: NodeId,
    pub paragraph_id: Option<NodeId>,
    pub rows: usize,
    pub cols: usize,
}

pub(crate) struct ObjectImageEntry {
    pub node_id: NodeId,
    pub paragraph_id: Option<NodeId>,
    pub name: String,
    pub alt_text: Option<String>,
    pub decorative: bool,
}

pub(crate) struct ObjectBookmarkEntry {
    pub id: Option<String>,
    pub name: String,
    pub paragraph_id: Option<NodeId>,
}

pub(crate) struct ObjectSectionEntry {
    pub number: usize,
    pub paragraph_id: Option<NodeId>,
    pub break_type: String,
}

pub(crate) struct ObjectHyperlinkEntry {
    pub node_id: NodeId,
    pub paragraph_id: NodeId,
    pub target: String,
    pub text: String,
}

pub(crate) struct ObjectNoteEntry {
    pub note_id: i32,
    pub paragraph_id: Option<NodeId>,
    pub ref_paragraph_id: Option<NodeId>,
    pub preview: String,
}

pub(crate) struct ObjectCommentEntry {
    pub comment_id: String,
    pub author: String,
    pub paragraph_id: Option<NodeId>,
    pub preview: String,
}

pub(crate) struct ObjectFieldEntry {
    pub kind: &'static str,
    pub instruction: String,
    pub paragraph_id: NodeId,
}

pub(crate) struct DocumentObjectInventory {
    pub tables: Vec<ObjectTableEntry>,
    pub images: Vec<ObjectImageEntry>,
    pub bookmarks: Vec<ObjectBookmarkEntry>,
    pub sections: Vec<ObjectSectionEntry>,
    pub hyperlinks: Vec<ObjectHyperlinkEntry>,
    pub footnotes: Vec<ObjectNoteEntry>,
    pub endnotes: Vec<ObjectNoteEntry>,
    pub comments: Vec<ObjectCommentEntry>,
    pub fields: Vec<ObjectFieldEntry>,
}

fn find_first_paragraph_in(root: &OoxmlElement) -> Option<NodeId> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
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

fn enclosing_paragraph_id(index: &PartIndex, mut node_id: NodeId) -> Option<NodeId> {
    for _ in 0..512 {
        if index.paragraph_ordinal(node_id).is_some() {
            return Some(node_id);
        }
        node_id = index.parent_of(node_id)?;
    }
    None
}

fn extract_drawing_name_and_alt(drawing: &OoxmlElement) -> (String, Option<String>) {
    let mut stack = vec![drawing];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::DrawingDocPr
            || (elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr")
        {
            let name = elem
                .attr(&XmlNamespace::None, "name")
                .unwrap_or("Image")
                .to_owned();
            let alt = elem
                .attr(&XmlNamespace::None, "descr")
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return (name, alt);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    ("Image".to_owned(), None)
}

fn collect_plain_inline_text(root: &OoxmlElement, max_chars: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![OoxmlNode::Element(std::sync::Arc::new(root.clone()))];
    while let Some(node) = stack.pop() {
        match node {
            OoxmlNode::Text(t) => {
                for ch in t.value.chars() {
                    if out.chars().count() >= max_chars {
                        return out;
                    }
                    out.push(ch);
                }
            }
            OoxmlNode::Element(el) => {
                for ch in el.children.iter().rev() {
                    stack.push(ch.clone());
                }
            }
        }
    }
    out
}

fn sect_break_type(sect_pr: &OoxmlElement) -> String {
    sect_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("type"))
        .and_then(|e| e.wml_attr("val"))
        .unwrap_or("nextPage")
        .to_owned()
}

struct BodyScanAcc {
    bookmarks: Vec<ObjectBookmarkEntry>,
    hyperlinks: Vec<ObjectHyperlinkEntry>,
    fields: Vec<ObjectFieldEntry>,
    footnote_refs: BTreeMap<i32, NodeId>,
    endnote_refs: BTreeMap<i32, NodeId>,
    comment_anchors: BTreeMap<String, NodeId>,
    sections: Vec<ObjectSectionEntry>,
    pending_section_start: bool,
    pending_section_break: String,
    active_complex_field: Option<(NodeId, String)>,
}

impl BodyScanAcc {
    fn new(first_para: Option<NodeId>) -> Self {
        Self {
            bookmarks: Vec::new(),
            hyperlinks: Vec::new(),
            fields: Vec::new(),
            footnote_refs: BTreeMap::new(),
            endnote_refs: BTreeMap::new(),
            comment_anchors: BTreeMap::new(),
            sections: vec![ObjectSectionEntry {
                number: 1,
                paragraph_id: first_para,
                break_type: "nextPage".to_owned(),
            }],
            pending_section_start: false,
            pending_section_break: String::new(),
            active_complex_field: None,
        }
    }
}

fn scan_bookmark_or_link(
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    pkg: &OoxmlPackage,
    main_id: &PartId,
    acc: &mut BodyScanAcc,
) -> bool {
    if elem.is_wml("bookmarkStart") {
        if let Some(name) = elem.wml_attr("name")
            && !name.is_empty()
            && name != "_GoBack"
        {
            acc.bookmarks.push(ObjectBookmarkEntry {
                id: elem.wml_attr("id").map(str::to_owned),
                name: name.to_owned(),
                paragraph_id: cur_para,
            });
        }
        return true;
    }
    if elem.is_wml("hyperlink") {
        if let Some(pid) = cur_para {
            let rel_target = elem
                .attr(&XmlNamespace::Rels, "id")
                .and_then(|rid| pkg.relationships().find_by_id(Some(main_id), rid))
                .map(|r| r.raw_target.clone());
            let anchor_target = elem.wml_attr("anchor").map(|a| format!("#{a}"));
            acc.hyperlinks.push(ObjectHyperlinkEntry {
                node_id: elem.id,
                paragraph_id: pid,
                target: rel_target.or(anchor_target).unwrap_or_default(),
                text: collect_plain_inline_text(elem, 120),
            });
        }
        return true;
    }
    false
}

fn scan_field_element(elem: &OoxmlElement, pid: NodeId, acc: &mut BodyScanAcc) -> bool {
    if elem.is_wml("fldSimple") {
        let instr = elem.wml_attr("instr").unwrap_or("").trim().to_owned();
        acc.fields.push(ObjectFieldEntry {
            kind: "simple",
            instruction: instr,
            paragraph_id: pid,
        });
        return true;
    }
    if elem.is_wml("fldChar") {
        match elem.wml_attr("fldCharType") {
            Some("begin") => acc.active_complex_field = Some((pid, String::new())),
            Some("separate" | "end") => {
                if let Some((f_pid, instr)) = acc.active_complex_field.take() {
                    acc.fields.push(ObjectFieldEntry {
                        kind: "complex",
                        instruction: instr.trim().to_owned(),
                        paragraph_id: f_pid,
                    });
                }
            }
            _ => {}
        }
        return true;
    }
    if elem.is_wml("instrText") {
        if let Some((_, ref mut buf)) = acc.active_complex_field {
            buf.push_str(&collect_plain_inline_text(elem, 200));
        }
        return true;
    }
    false
}

fn handle_body_scan_element(
    elem: &OoxmlElement,
    cur_para: Option<NodeId>,
    pkg: &OoxmlPackage,
    main_id: &PartId,
    acc: &mut BodyScanAcc,
) {
    if elem.is_wml("p") {
        if acc.pending_section_start {
            acc.sections.push(ObjectSectionEntry {
                number: acc.sections.len() + 1,
                paragraph_id: Some(elem.id),
                break_type: std::mem::take(&mut acc.pending_section_break),
            });
            acc.pending_section_start = false;
        }
        return;
    }
    if elem.is_wml("sectPr") && cur_para.is_some() {
        acc.pending_section_start = true;
        acc.pending_section_break = sect_break_type(elem);
        return;
    }
    if scan_bookmark_or_link(elem, cur_para, pkg, main_id, acc) {
        return;
    }
    let Some(pid) = cur_para else {
        return;
    };
    if scan_field_element(elem, pid, acc) {
        return;
    }
    if let Some(id) = elem
        .wml_attr("id")
        .and_then(|s| s.trim().parse::<i32>().ok())
    {
        if elem.is_wml("footnoteReference") {
            acc.footnote_refs.entry(id).or_insert(pid);
            return;
        }
        if elem.is_wml("endnoteReference") {
            acc.endnote_refs.entry(id).or_insert(pid);
            return;
        }
    }
    if (elem.is_wml("commentRangeStart") || elem.is_wml("commentReference"))
        && let Some(cid) = elem.wml_attr("id")
    {
        acc.comment_anchors.entry(cid.to_owned()).or_insert(pid);
    }
}

fn collect_note_objects(
    session: &EditorSession,
    note_kind: NoteKind,
    ref_map: &BTreeMap<i32, NodeId>,
) -> Vec<ObjectNoteEntry> {
    let scope = StoryScope::NotesPart { note_kind };
    let Ok((_, part, _)) = resolve_story(session, &scope) else {
        return Vec::new();
    };
    let elem_name = match note_kind {
        NoteKind::Footnote => "footnote",
        NoteKind::Endnote => "endnote",
    };
    let mut out = Vec::new();
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if !el.is_wml(elem_name) {
            continue;
        }
        let Some(note_id) = el
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|&id| id > 0)
        else {
            continue;
        };
        let para_id = find_first_paragraph_in(el);
        let preview = para_id
            .and_then(|pid| find_element_with_index(part, &PartIndex::build(part), pid))
            .map(project_final_paragraph_text)
            .unwrap_or_default();
        let preview_trimmed: String = preview.chars().take(120).collect();
        out.push(ObjectNoteEntry {
            note_id,
            paragraph_id: para_id,
            ref_paragraph_id: ref_map.get(&note_id).copied(),
            preview: preview_trimmed,
        });
    }
    out
}

pub(crate) fn collect_document_object_inventory(
    session: &EditorSession,
) -> DocumentObjectInventory {
    let pkg = session.package();
    let main_id = pkg.main_part_id();
    let body_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let first_para = body_idx.paragraphs().first().copied();

    let mut tables = Vec::with_capacity(body_idx.tables().len());
    for &tbl_id in body_idx.tables() {
        let Some(tbl) = find_element_with_index(body_part, body_idx, tbl_id) else {
            continue;
        };
        let rows: Vec<&OoxmlElement> = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(AsRef::as_ref)
            .filter(|e| e.kind == NodeKind::TableRow || e.is_wml("tr"))
            .collect();
        let cols = rows
            .iter()
            .map(|r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
                    .count()
            })
            .max()
            .unwrap_or(0);
        tables.push(ObjectTableEntry {
            node_id: tbl_id,
            paragraph_id: find_first_paragraph_in(tbl),
            rows: rows.len(),
            cols,
        });
    }

    let mut images = Vec::with_capacity(body_idx.drawings().len());
    for &drawing_id in body_idx.drawings() {
        let Some(drawing) = find_element_with_index(body_part, body_idx, drawing_id) else {
            continue;
        };
        let (name, alt_text) = extract_drawing_name_and_alt(drawing);
        images.push(ObjectImageEntry {
            node_id: drawing_id,
            paragraph_id: enclosing_paragraph_id(body_idx, drawing_id),
            name,
            alt_text,
            decorative: read_drawing_decorative(drawing),
        });
    }

    let mut acc = BodyScanAcc::new(first_para);
    let mut stack: Vec<(&OoxmlElement, Option<NodeId>)> = vec![(&body_part.root, None)];
    while let Some((elem, cur_para)) = stack.pop() {
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        handle_body_scan_element(elem, cur_para, pkg, main_id, &mut acc);
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para));
            }
        }
    }

    let footnotes = collect_note_objects(session, NoteKind::Footnote, &acc.footnote_refs);
    let endnotes = collect_note_objects(session, NoteKind::Endnote, &acc.endnote_refs);
    let comments = list_comments(pkg)
        .into_iter()
        .map(|c| {
            let pid = acc.comment_anchors.get(&c.id).copied();
            let preview: String = c.text.chars().take(120).collect();
            ObjectCommentEntry {
                comment_id: c.id,
                author: c.author,
                paragraph_id: pid,
                preview,
            }
        })
        .collect();

    DocumentObjectInventory {
        tables,
        images,
        bookmarks: acc.bookmarks,
        sections: acc.sections,
        hyperlinks: acc.hyperlinks,
        footnotes,
        endnotes,
        comments,
        fields: acc.fields,
    }
}

fn exec_doc_get_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;

    let pkg = session.package();
    let core = read_core_properties(pkg);
    let custom = read_custom_properties(pkg);
    let first_page_number = read_first_section_page_number_start(pkg);
    let app = read_app_properties_summary(pkg);
    let snap = session.snapshot();
    let pages = session
        .ensure_layout()
        .map_or(snap.page_count, |l| l.total_pages());
    let body_idx = session.store().body().index();

    Ok((
        false,
        json!({
            "core": core_properties_to_json(&core),
            "custom": custom,
            "firstPageNumber": first_page_number,
            "app": {
                "application": app.application,
                "appVersion": app.app_version,
                "template": app.template,
                "company": app.company,
                "pages": app.pages,
                "words": app.words,
                "characters": app.characters,
                "charactersWithSpaces": app.characters_with_spaces,
                "paragraphs": app.paragraphs,
                "lines": app.lines,
            },
            "stats": {
                "pages": pages,
                "words": snap.word_count,
                "characters": snap.char_count,
                "charactersNoSpaces": snap.char_count_no_spaces,
                "paragraphs": body_idx.paragraphs().len(),
                "tables": body_idx.tables().len(),
                "images": body_idx.drawings().len(),
            },
        }),
    ))
}

fn validate_object_kind_filter(kind: Option<&str>) -> Result<Option<&str>, CommandError> {
    let Some(k) = kind else {
        return Ok(None);
    };
    match k {
        "all" => Ok(None),
        "tables" | "images" | "bookmarks" | "sections" | "hyperlinks" | "footnotes"
        | "endnotes" | "comments" | "fields" => Ok(Some(k)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported object kind filter `{other}`"
        ))),
    }
}

fn take_capped_json<T>(
    include: bool,
    items: &[T],
    limit: usize,
    truncated: &mut bool,
    map_fn: impl Fn(usize, &T) -> Value,
) -> Vec<Value> {
    if !include {
        return Vec::new();
    }
    if items.len() > limit {
        *truncated = true;
    }
    items
        .iter()
        .take(limit)
        .enumerate()
        .map(|(i, item)| map_fn(i, item))
        .collect()
}

fn exec_doc_list_objects(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["kind", "limit"])?;
    let filter_kind = validate_object_kind_filter(opt_str(map, "kind")?)?;
    let limit = opt_usize(map, "limit")?
        .unwrap_or(DEFAULT_OBJECT_LIMIT)
        .min(MAX_OBJECT_LIMIT);

    let inv = collect_document_object_inventory(session);
    let mut truncated = false;
    let include = |k: &str| filter_kind.is_none_or(|f| f == k);

    let tables = take_capped_json(
        include("tables"),
        &inv.tables,
        limit,
        &mut truncated,
        |i, t| json!({ "index": i, "nodeId": t.node_id.0, "paragraphId": t.paragraph_id.map(|p| p.0), "rows": t.rows, "cols": t.cols }),
    );
    let images = take_capped_json(
        include("images"),
        &inv.images,
        limit,
        &mut truncated,
        |i, img| json!({ "index": i, "nodeId": img.node_id.0, "paragraphId": img.paragraph_id.map(|p| p.0), "name": img.name, "altText": img.alt_text, "decorative": img.decorative }),
    );
    let bookmarks = take_capped_json(
        include("bookmarks"),
        &inv.bookmarks,
        limit,
        &mut truncated,
        |i, bm| json!({ "index": i, "id": bm.id, "name": bm.name, "paragraphId": bm.paragraph_id.map(|p| p.0) }),
    );
    let sections = take_capped_json(
        include("sections"),
        &inv.sections,
        limit,
        &mut truncated,
        |i, sec| json!({ "index": i, "number": sec.number, "paragraphId": sec.paragraph_id.map(|p| p.0), "breakType": sec.break_type }),
    );
    let hyperlinks = take_capped_json(
        include("hyperlinks"),
        &inv.hyperlinks,
        limit,
        &mut truncated,
        |i, hl| json!({ "index": i, "nodeId": hl.node_id.0, "paragraphId": hl.paragraph_id.0, "target": hl.target, "text": hl.text }),
    );
    let footnotes = take_capped_json(
        include("footnotes"),
        &inv.footnotes,
        limit,
        &mut truncated,
        |i, f| json!({ "index": i, "noteId": f.note_id, "paragraphId": f.paragraph_id.map(|p| p.0), "refParagraphId": f.ref_paragraph_id.map(|p| p.0), "preview": f.preview }),
    );
    let endnotes = take_capped_json(
        include("endnotes"),
        &inv.endnotes,
        limit,
        &mut truncated,
        |i, e| json!({ "index": i, "noteId": e.note_id, "paragraphId": e.paragraph_id.map(|p| p.0), "refParagraphId": e.ref_paragraph_id.map(|p| p.0), "preview": e.preview }),
    );
    let comments = take_capped_json(
        include("comments"),
        &inv.comments,
        limit,
        &mut truncated,
        |i, c| json!({ "index": i, "commentId": c.comment_id, "author": c.author, "paragraphId": c.paragraph_id.map(|p| p.0), "preview": c.preview }),
    );
    let fields = take_capped_json(
        include("fields"),
        &inv.fields,
        limit,
        &mut truncated,
        |i, fld| json!({ "index": i, "kind": fld.kind, "instruction": fld.instruction, "paragraphId": fld.paragraph_id.0 }),
    );

    Ok((
        false,
        json!({
            "tables": tables,
            "images": images,
            "bookmarks": bookmarks,
            "sections": sections,
            "hyperlinks": hyperlinks,
            "footnotes": footnotes,
            "endnotes": endnotes,
            "comments": comments,
            "fields": fields,
            "counts": {
                "tables": inv.tables.len(),
                "images": inv.images.len(),
                "bookmarks": inv.bookmarks.len(),
                "sections": inv.sections.len(),
                "hyperlinks": inv.hyperlinks.len(),
                "footnotes": inv.footnotes.len(),
                "endnotes": inv.endnotes.len(),
                "comments": inv.comments.len(),
                "fields": inv.fields.len(),
            },
            "truncated": truncated,
        }),
    ))
}

fn validate_xref_target_kind(kind: Option<&str>) -> Result<Option<&str>, CommandError> {
    let Some(k) = kind else {
        return Ok(None);
    };
    match k {
        "all" => Ok(None),
        "heading" | "bookmark" | "caption" | "numberedItem" | "footnote" | "endnote" => Ok(Some(k)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cross-reference targetKind `{other}`"
        ))),
    }
}

fn record_block_para_pages(
    blocks: &[BlockBox],
    page_num: &str,
    out: &mut BTreeMap<NodeId, String>,
) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                out.entry(p.paragraph_id)
                    .or_insert_with(|| page_num.to_owned());
            }
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        record_block_para_pages(&cell.blocks, page_num, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_layout_para_pages(layout: &DocumentLayout) -> BTreeMap<NodeId, String> {
    let mut out = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            record_block_para_pages(&col.blocks, &page.formatted_page_number, &mut out);
        }
    }
    out
}

fn collect_para_bookmark_map(inv: &DocumentObjectInventory) -> BTreeMap<NodeId, String> {
    let mut out = BTreeMap::new();
    for bm in &inv.bookmarks {
        if let Some(pid) = bm.paragraph_id {
            out.entry(pid).or_insert_with(|| bm.name.clone());
        }
    }
    out
}

fn collect_xref_headings(
    session: &EditorSession,
    cascade: &StyleCascade,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let heading_fallbacks = build_style_heading_fallbacks(session.package());
    for &pid in body_idx.paragraphs() {
        let ctx = block_del_context_indexed(main_part, body_idx, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_idx, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(cascade, para, mode);
        let Some(level) = resolve_paragraph_heading_level(para, &para_style, &heading_fallbacks)
        else {
            continue;
        };
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        out.push(json!({
            "targetKind": "heading",
            "paragraphId": pid.0,
            "level": level,
            "bookmark": para_bms.get(&pid),
            "display": text.trim(),
            "pageNumber": para_pages.get(&pid),
        }));
    }
}

fn collect_xref_bookmarks(
    inv: &DocumentObjectInventory,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    for bm in &inv.bookmarks {
        out.push(json!({
            "targetKind": "bookmark",
            "paragraphId": bm.paragraph_id.map(|p| p.0),
            "bookmark": bm.name,
            "display": bm.name,
            "pageNumber": bm.paragraph_id.and_then(|pid| para_pages.get(&pid)),
        }));
    }
}

fn collect_xref_captions(
    layout: &DocumentLayout,
    label_filter: Option<&str>,
    out: &mut Vec<Value>,
) {
    for cap in layout.caption_entries.iter() {
        if let Some(f) = label_filter
            && !cap.label.eq_ignore_ascii_case(f)
        {
            continue;
        }
        out.push(json!({
            "targetKind": "caption",
            "paragraphId": cap.paragraph_id.0,
            "label": cap.label,
            "seqValue": cap.seq_value,
            "bookmark": cap.bookmark,
            "display": cap.text,
            "pageNumber": cap.page_number,
        }));
    }
}

fn collect_xref_numbered_items(
    session: &EditorSession,
    cascade: &StyleCascade,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    let pkg = session.package();
    let main_part = pkg.main_part();
    let body_idx = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let compat = CompatibilityProfile::from_package(pkg);
    let mut resolver = NumberingResolver::from_package(pkg, &compat, cascade);

    for &pid in body_idx.paragraphs() {
        let ctx = block_del_context_indexed(main_part, body_idx, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_idx, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(cascade, para, mode);
        let Some(num_id) = para_style.num_id.as_deref() else {
            continue;
        };
        let Some(item) = resolver.advance(num_id, para_style.ilvl.unwrap_or(0).min(8)) else {
            continue;
        };
        if matches!(item.num_fmt, NumberFormat::Bullet | NumberFormat::None) {
            continue;
        }
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        let display = format!("{} {}", item.marker_text, text.trim());
        out.push(json!({
            "targetKind": "numberedItem",
            "paragraphId": pid.0,
            "label": item.marker_text,
            "bookmark": para_bms.get(&pid),
            "display": display.trim(),
            "pageNumber": para_pages.get(&pid),
        }));
    }
}

fn collect_xref_notes(
    notes: &[ObjectNoteEntry],
    target_kind: &str,
    para_bms: &BTreeMap<NodeId, String>,
    para_pages: &BTreeMap<NodeId, String>,
    out: &mut Vec<Value>,
) {
    for (idx, note) in notes.iter().enumerate() {
        let ord = idx.saturating_add(1).to_string();
        let pid = note.ref_paragraph_id.or(note.paragraph_id);
        let display = if note.preview.trim().is_empty() {
            ord.clone()
        } else {
            format!("{ord} {}", note.preview.trim())
        };
        out.push(json!({
            "targetKind": target_kind,
            "noteId": note.note_id,
            "paragraphId": pid.map(|p| p.0),
            "refParagraphId": note.ref_paragraph_id.map(|p| p.0),
            "label": ord,
            "bookmark": note.ref_paragraph_id.and_then(|p| para_bms.get(&p)),
            "display": display,
            "pageNumber": note.ref_paragraph_id.and_then(|p| para_pages.get(&p)),
        }));
    }
}

fn exec_doc_cross_reference_targets(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["targetKind", "label"])?;
    let filter_kind = validate_xref_target_kind(opt_str(map, "targetKind")?)?;
    let label_filter = opt_str(map, "label")?
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let layout = session.ensure_print_layout_arc()?;
    let inv = collect_document_object_inventory(session);
    let cascade = build_cascade(session);
    let para_bms = collect_para_bookmark_map(&inv);
    let para_pages = collect_layout_para_pages(&layout);

    let mut caption_labels = BTreeSet::from([
        "Equation".to_owned(),
        "Figure".to_owned(),
        "Table".to_owned(),
    ]);
    for cap in layout.caption_entries.iter() {
        caption_labels.insert(cap.label.clone());
    }

    let want = |k: &str| filter_kind.is_none_or(|f| f == k);
    let mut targets = Vec::new();
    if want("heading") {
        collect_xref_headings(session, &cascade, &para_bms, &para_pages, &mut targets);
    }
    if want("bookmark") {
        collect_xref_bookmarks(&inv, &para_pages, &mut targets);
    }
    if want("caption") {
        collect_xref_captions(&layout, label_filter, &mut targets);
    }
    if want("numberedItem") {
        collect_xref_numbered_items(session, &cascade, &para_bms, &para_pages, &mut targets);
    }
    if want("footnote") {
        collect_xref_notes(
            &inv.footnotes,
            "footnote",
            &para_bms,
            &para_pages,
            &mut targets,
        );
    }
    if want("endnote") {
        collect_xref_notes(
            &inv.endnotes,
            "endnote",
            &para_bms,
            &para_pages,
            &mut targets,
        );
    }

    let labels: Vec<String> = caption_labels.into_iter().collect();
    Ok((
        false,
        json!({
            "targets": targets,
            "captionLabels": labels,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{CommandId, MarkupViewMode, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES,
        CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS,
        REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoryScope,
        TransactionOptions, TreeDocOp, WML_NS, write_zip_deterministic,
    };
    use serde_json::{Value, json};

    use crate::builtin_registry;
    use crate::commands::{CommandOutcome, CommandRequest};
    use crate::control::{ControlClient, ControlServer, ControlServerConfig};
    use crate::error::CommandError;
    use crate::host::QueuedDocumentHost;
    use crate::limits::{MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS, MAX_SELECTED_TEXT_CHARS};
    use crate::session::{EditorSession, SessionConfig};

    fn cmd(id: &str) -> CommandId {
        CommandId::new(id).expect("valid CommandId")
    }

    fn exec(
        session: &mut EditorSession,
        id: &str,
        params: Value,
    ) -> Result<CommandOutcome, CommandError> {
        session.execute_command(CommandRequest::new(cmd(id), params))
    }

    #[test]
    fn query_commands_registered_and_non_mutating() {
        let reg = builtin_registry();
        for id in [
            "doc.getText",
            "doc.getParagraphs",
            "doc.getTables",
            "doc.getOutline",
            "doc.getSelection",
            "doc.setSelection",
            "doc.listCommands",
        ] {
            let meta = reg
                .meta(id)
                .unwrap_or_else(|| panic!("missing built-in query command `{id}`"));
            assert!(!meta.mutates_document, "{id} must be non-mutating");
            assert!(
                !meta.blocks_under_track_revisions,
                "{id} must work under trackRevisions"
            );
        }
    }

    #[test]
    fn get_text_truncates_and_honors_markup_modes_and_stories() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:r><w:t xml:space="preserve">Keep </w:t></w:r><w:del w:id="1" w:author="Bob"><w:r><w:delText>Old</w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice"><w:r><w:t>New</w:t></w:r></w:ins></w:p>
              <w:del w:id="3" w:author="Bob"><w:p><w:r><w:delText>DeletedPara</w:delText></w:r></w:p></w:del>
              <w:p><w:r><w:t>Tail 😀</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let header_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HeaderText</w:t></w:r></w:p></w:hdr>"#
        );
        let fn_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>NoteText</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), header_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let no_markup = exec(&mut session, "doc.getText", json!({})).unwrap();
        assert_eq!(no_markup.data["text"], "Keep New\nTail 😀");
        assert_eq!(no_markup.data["totalChars"], 15);
        assert_eq!(no_markup.data["returnedChars"], 15);
        assert_eq!(no_markup.data["truncated"], false);
        assert_eq!(no_markup.data["markupMode"], "noMarkup");

        let truncated = exec(&mut session, "doc.getText", json!({ "maxChars": 7 })).unwrap();
        assert_eq!(truncated.data["text"], "Keep Ne");
        assert_eq!(truncated.data["totalChars"], 15);
        assert_eq!(truncated.data["returnedChars"], 7);
        assert_eq!(truncated.data["truncated"], true);

        session.set_markup_mode(MarkupViewMode::AllMarkup);
        let all_markup = exec(&mut session, "doc.getText", json!({})).unwrap();
        assert_eq!(all_markup.data["text"], "Keep OldNew\nDeletedPara\nTail 😀");
        assert_eq!(all_markup.data["markupMode"], "allMarkup");

        session.set_markup_mode(MarkupViewMode::Original);
        let original = exec(&mut session, "doc.getText", json!({})).unwrap();
        assert_eq!(original.data["text"], "Keep Old\nDeletedPara\nTail 😀");
        assert_eq!(original.data["markupMode"], "original");

        let hdr = exec(
            &mut session,
            "doc.getText",
            json!({ "story": StoryScope::HeaderFooter { rel_id: "rId3".to_owned() } }),
        )
        .unwrap();
        assert_eq!(hdr.data["text"], "HeaderText");

        // Relationship pointing to non-header/footer part (styles.xml) must fail cleanly.
        let bad_rel = exec(
            &mut session,
            "doc.getText",
            json!({ "story": StoryScope::HeaderFooter { rel_id: "rId1".to_owned() } }),
        )
        .unwrap_err();
        assert!(matches!(bad_rel, CommandError::BadRequest(_)));

        let err = exec(&mut session, "doc.getText", json!({ "bogus": true })).unwrap_err();
        assert!(matches!(err, CommandError::BadRequest(_)));
    }

    fn new_normal_session() -> EditorSession {
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    #[test]
    fn get_paragraphs_paginates_and_projects_styles_lists_and_runs() {
        let mut session = new_normal_session();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Heading Alpha" }),
        )
        .unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Bold 😀" }),
        )
        .unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::SetParagraphProperties {
                        paragraph_id: p1,
                        properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading2")],
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: None,
                    },
                    TreeDocOp::SetListNumbering {
                        paragraph_id: p1,
                        num_id: Some("7".to_owned()),
                        level: Some(2),
                        list_kind: Some(rocx_store::ListKind::Ordered),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        exec(&mut session, "edit.selectAll", json!({})).unwrap();
        let _ = exec(&mut session, "text.bold", json!({ "value": true })).unwrap();

        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let page1 = exec(
            &mut session,
            "doc.getParagraphs",
            json!({ "offset": 0, "limit": 1, "includeRuns": true }),
        )
        .unwrap();
        assert_eq!(page1.data["totalParagraphs"], 2);
        assert_eq!(page1.data["offset"], 0);
        assert_eq!(page1.data["limit"], 1);
        assert_eq!(page1.data["truncated"], true);
        let para0 = &page1.data["paragraphs"][0];
        assert_eq!(para0["index"], 0);
        assert_eq!(para0["nodeId"], p0.0);
        assert_eq!(para0["styleId"], "Heading1");
        assert_eq!(para0["headingLevel"], 1);
        assert_eq!(para0["text"], "Heading Alpha");
        assert_eq!(para0["utf16Len"], 13);
        let runs0 = para0["runs"].as_array().expect("runs present");
        assert!(!runs0.is_empty());
        assert_eq!(runs0[0]["bold"], true);

        let page2 = exec(
            &mut session,
            "doc.getParagraphs",
            json!({ "offset": 1, "limit": 10, "includeRuns": false }),
        )
        .unwrap();
        assert_eq!(page2.data["truncated"], false);
        let para1 = &page2.data["paragraphs"][0];
        assert_eq!(para1["index"], 1);
        assert_eq!(para1["styleId"], "Heading2");
        assert_eq!(para1["headingLevel"], 2);
        assert_eq!(para1["listNumId"], "7");
        assert_eq!(para1["listLevel"], 2);
        assert_eq!(para1["utf16Len"], 7);
        assert!(para1.get("runs").is_none());
    }

    #[test]
    fn get_paragraphs_empty_slice_returns_early_with_matching_schema() {
        let mut session = new_normal_session();
        exec(&mut session, "edit.insertText", json!({ "text": "Para 0" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Para 1" })).unwrap();

        let zero_limit = exec(
            &mut session,
            "doc.getParagraphs",
            json!({ "offset": 0, "limit": 0 }),
        )
        .unwrap();
        assert_eq!(zero_limit.data["paragraphs"], json!([]));
        assert_eq!(zero_limit.data["totalParagraphs"], 2);
        assert_eq!(zero_limit.data["offset"], 0);
        assert_eq!(zero_limit.data["limit"], 0);
        assert_eq!(zero_limit.data["truncated"], true);

        let past_end = exec(
            &mut session,
            "doc.getParagraphs",
            json!({ "offset": 99, "limit": 10 }),
        )
        .unwrap();
        assert_eq!(past_end.data["paragraphs"], json!([]));
        assert_eq!(past_end.data["totalParagraphs"], 2);
        assert_eq!(past_end.data["offset"], 99);
        assert_eq!(past_end.data["limit"], 10);
        assert_eq!(past_end.data["truncated"], false);
    }

    #[test]
    fn get_tables_and_outline_project_and_truncate_cleanly() {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Sec 1".to_owned(),
                    },
                    TreeDocOp::SetParagraphProperties {
                        paragraph_id: p0,
                        properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                        suppress_line_numbers: None,
                        suppress_auto_hyphens: None,
                    },
                    TreeDocOp::InsertTable {
                        anchor_block_id: p0,
                        insert_after: true,
                        rows: 2,
                        cols: 3,
                        column_widths_twips: None,
                        style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let paras = session.store().body().index().paragraphs().to_vec();
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: paras[1],
                    offset: 0,
                    text: "Cell00".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let outline = exec(&mut session, "doc.getOutline", json!({})).unwrap();
        assert_eq!(outline.data["totalEntries"], 1);
        assert_eq!(outline.data["truncated"], false);
        assert_eq!(outline.data["entries"][0]["paragraphIndex"], 0);
        assert_eq!(outline.data["entries"][0]["level"], 1);
        assert_eq!(outline.data["entries"][0]["text"], "Sec 1");

        let outline_cap = exec(&mut session, "doc.getOutline", json!({ "maxEntries": 0 })).unwrap();
        assert_eq!(outline_cap.data["totalEntries"], 1);
        assert_eq!(outline_cap.data["truncated"], true);

        let tables = exec(
            &mut session,
            "doc.getTables",
            json!({ "maxCellsPerTable": 4 }),
        )
        .unwrap();
        assert_eq!(tables.data["totalTables"], 1);
        assert_eq!(tables.data["truncated"], false);
        let t0 = &tables.data["tables"][0];
        assert_eq!(t0["rowCount"], 2);
        assert_eq!(t0["colCount"], 3);
        assert_eq!(t0["cellsTruncated"], true);
        assert_eq!(t0["rows"][0][0]["text"], "Cell00");
        assert_eq!(t0["rows"][0][0]["paragraphIndices"], json!([1]));
    }

    #[test]
    fn selection_commands_handle_indices_node_ids_clamping_and_bounds() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "A😀B" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        exec(&mut session, "edit.insertText", json!({ "text": "Second" })).unwrap();

        // Odd UTF-16 offset `2` inside "A😀B" clamps to `1`, and `999` clamps to `4`.
        let set_surr = exec(
            &mut session,
            "doc.setSelection",
            json!({ "paragraphIndex": 0, "anchorOffset": 2, "focusOffset": 999 }),
        )
        .unwrap();
        assert_eq!(set_surr.data["anchorParagraphIndex"], 0);
        assert_eq!(set_surr.data["anchorOffset"], 1);
        assert_eq!(set_surr.data["focusParagraphIndex"], 0);
        assert_eq!(set_surr.data["focusOffset"], 4);
        assert_eq!(set_surr.data["isCollapsed"], false);

        let got = exec(&mut session, "doc.getSelection", json!({})).unwrap();
        assert_eq!(got.data["selectedText"], "😀B");
        assert_eq!(got.data["textTruncated"], false);

        // Select across paragraphs by nodeId.
        let set_nodes = exec(
            &mut session,
            "doc.setSelection",
            json!({ "nodeId": p0.0, "anchorOffset": 1, "focusNodeId": p1.0, "focusOffset": 3 }),
        )
        .unwrap();
        assert_eq!(set_nodes.data["anchorParagraphId"], p0.0);
        assert_eq!(set_nodes.data["focusParagraphId"], p1.0);
        let got_multi = exec(&mut session, "doc.getSelection", json!({})).unwrap();
        assert_eq!(got_multi.data["selectedText"], "😀B\nSec");

        // Mutually exclusive params must fail cleanly.
        assert!(matches!(
            exec(
                &mut session,
                "doc.setSelection",
                json!({ "paragraphIndex": 0, "nodeId": p0.0 })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));
        assert!(matches!(
            exec(
                &mut session,
                "doc.setSelection",
                json!({ "paragraphIndex": 0, "focusParagraphIndex": 1, "focusNodeId": p1.0 })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));

        // Selected text exceeding MAX_SELECTED_TEXT_CHARS sets textTruncated = true.
        let huge = "x".repeat(MAX_SELECTED_TEXT_CHARS + 25);
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: huge,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        exec(
            &mut session,
            "doc.setSelection",
            json!({ "paragraphIndex": 1, "anchorOffset": 0, "focusOffset": 999_999 }),
        )
        .unwrap();
        let big_sel = exec(&mut session, "doc.getSelection", json!({})).unwrap();
        assert_eq!(big_sel.data["textTruncated"], true);
        assert_eq!(
            big_sel.data["selectedText"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            MAX_SELECTED_TEXT_CHARS
        );
    }

    #[test]
    fn list_commands_returns_sorted_filtered_metadata() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let all = exec(&mut session, "doc.listCommands", json!({})).unwrap();
        let total = all.data["total"].as_u64().unwrap();
        assert!(total >= 97);

        let doc_only = exec(
            &mut session,
            "doc.listCommands",
            json!({ "prefix": "doc." }),
        )
        .unwrap();
        let cmds = doc_only.data["commands"].as_array().unwrap();
        let ids: Vec<&str> = cmds.iter().map(|c| c["id"].as_str().unwrap()).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted);
        assert!(ids.contains(&"doc.getText"));
        assert!(ids.contains(&"doc.listCommands"));
        assert_eq!(doc_only.data["total"], ids.len());
    }

    fn session_from_xml(doc_xml: &str, styles_xml: &str) -> EditorSession {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    fn with_loopback_control<F>(mut session: EditorSession, name: &str, f: F)
    where
        F: FnOnce(&mut ControlClient),
    {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let profile_dir = std::env::temp_dir().join(format!(
            "rust-docx-query-ctrl-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&profile_dir);
        std::fs::create_dir_all(&profile_dir).unwrap();

        let (host_client, mut inbox) = QueuedDocumentHost::pair(16);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let pump = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                inbox.drain_on_main_thread(&mut session);
                std::thread::sleep(Duration::from_millis(1));
            }
            inbox.drain_on_main_thread(&mut session);
        });

        let mut server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.clone(),
                instance_id: name.to_owned(),
                auth_timeout: Duration::from_secs(2),
                max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
                max_connections: 4,
            },
            host_client,
        )
        .unwrap();
        let mut client =
            ControlClient::connect_from_profile(server.local_addr(), &profile_dir, name).unwrap();

        f(&mut client);

        drop(client);
        server.stop();
        stop.store(true, Ordering::Release);
        pump.join().unwrap();
        let _ = std::fs::remove_dir_all(&profile_dir);
    }

    fn control_exec(
        client: &mut ControlClient,
        id: &str,
        params: Value,
    ) -> Result<CommandOutcome, CommandError> {
        client.execute(CommandRequest::new(CommandId::new(id).unwrap(), params))
    }

    #[test]
    fn get_paragraphs_hides_deleted_and_uninserted_ghost_metadata() {
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
              <w:del w:id="1" w:author="Bob"><w:p><w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="1"/><w:numId w:val="5"/></w:numPr></w:pPr><w:r><w:delText>GoneHeading</w:delText></w:r></w:p></w:del>
              <w:ins w:id="2" w:author="Alice"><w:p><w:pPr><w:pStyle w:val="Heading2"/><w:numPr><w:ilvl w:val="2"/><w:numId w:val="9"/></w:numPr></w:pPr><w:r><w:t>AddedHeading</w:t></w:r></w:p></w:ins>
            </w:body></w:document>"#
        );
        let mut session = session_from_xml(&doc_xml, &styles);

        let no_markup = exec(
            &mut session,
            "doc.getParagraphs",
            json!({ "includeRuns": true }),
        )
        .unwrap();
        let paras_nm = no_markup.data["paragraphs"].as_array().unwrap();
        assert_eq!(paras_nm.len(), 3);
        assert_eq!(paras_nm[0]["visible"], true);
        assert_eq!(paras_nm[1]["visible"], false);
        assert_eq!(paras_nm[1]["text"], "");
        assert_eq!(paras_nm[1]["utf16Len"], 0);
        assert_eq!(paras_nm[1]["runs"], json!([]));
        assert!(paras_nm[1]["styleId"].is_null());
        assert!(paras_nm[1]["headingLevel"].is_null());
        assert!(paras_nm[1]["listNumId"].is_null());
        assert!(paras_nm[1]["listLevel"].is_null());
        assert_eq!(paras_nm[2]["visible"], true);
        assert_eq!(paras_nm[2]["headingLevel"], 2);
        assert_eq!(paras_nm[2]["listNumId"], "9");

        exec(
            &mut session,
            "review.setMarkupMode",
            json!({ "mode": "original" }),
        )
        .unwrap();
        let original = exec(&mut session, "doc.getParagraphs", json!({})).unwrap();
        let paras_orig = original.data["paragraphs"].as_array().unwrap();
        assert_eq!(paras_orig[1]["visible"], true);
        assert_eq!(paras_orig[1]["headingLevel"], 1);
        assert_eq!(paras_orig[1]["listNumId"], "5");
        assert_eq!(paras_orig[2]["visible"], false);
        assert!(paras_orig[2]["styleId"].is_null());
        assert!(paras_orig[2]["headingLevel"].is_null());
        assert!(paras_orig[2]["listNumId"].is_null());
        assert!(paras_orig[2]["listLevel"].is_null());
    }

    #[test]
    fn hostile_grid_span_does_not_overflow_table_col_count() {
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:tbl>
                <w:tr>
                  <w:tc><w:tcPr><w:gridSpan w:val="18446744073709551615"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                  <w:tc><w:tcPr><w:gridSpan w:val="18446744073709551615"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
              </w:tbl>
            </w:body></w:document>"#
        );
        let mut session = session_from_xml(&doc_xml, &styles);

        let res = exec(&mut session, "doc.getTables", json!({})).unwrap();
        assert_eq!(res.data["totalTables"], 1);
        assert!(res.data["tables"][0]["colCount"].as_u64().unwrap() > 0);
    }

    #[test]
    fn query_commands_enforce_1mib_byte_budget_over_real_control_server() {
        // 1. doc.getText with 262_144 4-byte emojis / JSON quotes exceeds 1 MiB without byte budget.
        let mut emoji_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = emoji_session.store().body().index().paragraphs()[0];
        emoji_session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "😀\"".repeat(131_072),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let direct_text = exec(
            &mut emoji_session,
            "doc.getText",
            json!({ "maxChars": 262_144 }),
        )
        .unwrap();
        assert_eq!(direct_text.data["truncated"], true);
        assert!(serde_json::to_vec(&direct_text.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        with_loopback_control(emoji_session, "textcap", |client| {
            let res = control_exec(client, "doc.getText", json!({ "maxChars": 262_144 })).unwrap();
            assert_eq!(res.data["truncated"], true);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        });

        // 2. Single huge paragraph and 200 large paragraphs (with/without includeRuns) stay <= byte cap.
        let mut single_huge_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let sh_p0 = single_huge_session.store().body().index().paragraphs()[0];
        single_huge_session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: sh_p0,
                    offset: 0,
                    text: "😀".repeat(300_000),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        with_loopback_control(single_huge_session, "hugepara", |client| {
            let res = control_exec(
                client,
                "doc.getParagraphs",
                json!({ "limit": 200, "includeRuns": true }),
            )
            .unwrap();
            assert_eq!(res.data["truncated"], true);
            assert_eq!(res.data["paragraphs"].as_array().unwrap().len(), 1);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        });

        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut varied_ascii = |len: usize| -> String {
            const ALPHABET: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 ";
            let mut s = String::with_capacity(len);
            for _ in 0..len {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let idx = ((seed >> 33) as usize) % ALPHABET.len();
                s.push(ALPHABET[idx] as char);
            }
            s
        };

        let mut many_paras_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
        for _ in 0..200 {
            many_paras_xml.push_str("<w:p><w:r><w:t>");
            many_paras_xml.push_str(&varied_ascii(7_500));
            many_paras_xml.push_str("</w:t></w:r></w:p>");
        }
        many_paras_xml.push_str("</w:body></w:document>");
        let many_paras_session = session_from_xml(
            &many_paras_xml,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
        );
        with_loopback_control(many_paras_session, "manyparas", |client| {
            let res = control_exec(
                client,
                "doc.getParagraphs",
                json!({ "limit": 200, "includeRuns": true }),
            )
            .unwrap();
            assert_eq!(res.data["truncated"], true);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        });

        // 3. doc.getTables across 50 tables (> 2,000 cumulative cells) + single huge cell stay <= byte cap.
        let mut tables_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
        for _ in 0..50 {
            tables_xml.push_str("<w:tbl>");
            for _ in 0..5 {
                tables_xml.push_str("<w:tr>");
                for _ in 0..10 {
                    tables_xml.push_str("<w:tc><w:p><w:r><w:t>");
                    tables_xml.push_str(&varied_ascii(32));
                    tables_xml.push_str("</w:t></w:r></w:p></w:tc>");
                }
                tables_xml.push_str("</w:tr>");
            }
            tables_xml.push_str("</w:tbl>");
        }
        tables_xml.push_str("</w:body></w:document>");
        let tables_session =
            session_from_xml(&tables_xml, &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#));
        with_loopback_control(tables_session, "manytables", |client| {
            let res = control_exec(
                client,
                "doc.getTables",
                json!({ "limit": 50, "maxCellsPerTable": 2_000 }),
            )
            .unwrap();
            assert_eq!(res.data["truncated"], true);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
            let total_cells: usize = res.data["tables"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|t| t["rows"].as_array().unwrap())
                .map(|r| r.as_array().unwrap().len())
                .sum();
            assert!(total_cells <= MAX_QUERY_TABLE_CELLS);
        });

        let mut huge_cell_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let hc_p0 = huge_cell_session.store().body().index().paragraphs()[0];
        huge_cell_session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTable {
                    anchor_block_id: hc_p0,
                    insert_after: true,
                    rows: 1,
                    cols: 1,
                    column_widths_twips: None,
                    style_id: None,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let cell_p = huge_cell_session.store().body().index().paragraphs()[1];
        huge_cell_session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: cell_p,
                    offset: 0,
                    text: "C".repeat(700_000),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        with_loopback_control(huge_cell_session, "hugecell", |client| {
            let res = control_exec(client, "doc.getTables", json!({})).unwrap();
            assert_eq!(res.data["truncated"], true);
            assert_eq!(res.data["tables"][0]["cellsTruncated"], true);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        });

        // 4. doc.getOutline across 500 huge headings stays <= byte cap.
        let heading_styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
        );
        let mut outline_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
        for _ in 0..500 {
            outline_xml.push_str(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>"#);
            outline_xml.push_str(&varied_ascii(2_500));
            outline_xml.push_str("</w:t></w:r></w:p>");
        }
        outline_xml.push_str("</w:body></w:document>");
        let outline_session = session_from_xml(&outline_xml, &heading_styles);
        with_loopback_control(outline_session, "hugeoutline", |client| {
            let res = control_exec(client, "doc.getOutline", json!({ "maxEntries": 500 })).unwrap();
            assert_eq!(res.data["truncated"], true);
            assert_eq!(res.data["totalEntries"], 500);
            assert!(serde_json::to_vec(&res.data).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
        });
    }

    fn build_rich_objects_session() -> EditorSession {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/><w:bookmarkStart w:id="1" w:name="BmOne"/><w:r><w:t>P0</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:r><w:footnoteReference w:id="1"/></w:r><w:hyperlink r:id="rId6"><w:r><w:t>ExtSite</w:t></w:r></w:hyperlink><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/></w:sectPr></w:pPr><w:commentRangeStart w:id="1"/><w:r><w:t>Middle</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:bookmarkStart w:id="2" w:name="BmTwo"/><w:r><w:t>Sec2</w:t></w:r><w:bookmarkEnd w:id="2"/><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="2"/></w:r></w:p>
                <w:p><w:hyperlink w:anchor="BmOne"><w:r><w:t>Internal</w:t></w:r></w:hyperlink><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> DATE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Today</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:commentReference w:id="2"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> AUTHOR </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:id="0"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>First foot</w:t></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:t>Second foot</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="0"><w:p/></w:endnote><w:endnote w:id="1"><w:p><w:r><w:t>First end</w:t></w:r></w:p></w:endnote><w:endnote w:id="2"><w:p><w:r><w:t>Second end</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>First remark</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Second remark</w:t></w:r></w:p></w:comment></w:comments>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/><Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId6" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let pids = s.store().body().index().paragraphs().to_vec();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let img1 = exec(
            &mut s,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "Pic1", "altText": "Alt 1" }),
        )
        .unwrap();
        assert!(img1.changed);
        exec(
            &mut s,
            "doc.setSelection",
            json!({ "nodeId": pids[3].0, "anchorOffset": 0 }),
        )
        .unwrap();
        let img2 = exec(
            &mut s,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "Pic2" }),
        )
        .unwrap();
        let deco_id = img2.data["drawingId"].as_u64().unwrap();
        exec(
            &mut s,
            "image.altText",
            json!({ "drawingId": deco_id, "decorative": true }),
        )
        .unwrap();
        exec(
            &mut s,
            "table.insert",
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        )
        .unwrap();
        exec(
            &mut s,
            "doc.setSelection",
            json!({ "nodeId": pids[4].0, "anchorOffset": 0 }),
        )
        .unwrap();
        exec(
            &mut s,
            "table.insert",
            json!({ "rows": 1, "cols": 3, "insertAfter": true }),
        )
        .unwrap();
        s
    }

    fn assert_rich_objects_all(s: &mut EditorSession) {
        let all = exec(s, "doc.listObjects", json!({ "kind": "all" })).unwrap();
        assert!(!all.changed);
        assert_eq!(all.data["truncated"], false);
        for (cat, expected_count) in [
            ("tables", 2usize),
            ("images", 2),
            ("bookmarks", 2),
            ("sections", 2),
            ("hyperlinks", 2),
            ("footnotes", 2),
            ("endnotes", 2),
            ("comments", 2),
            ("fields", 3),
        ] {
            assert_eq!(all.data["counts"][cat], expected_count, "count `{cat}`");
        }
        assert_eq!(all.data["images"][0]["altText"], "Alt 1");
        assert_eq!(all.data["images"][0]["decorative"], false);
        assert_eq!(all.data["images"][1]["decorative"], true);
        assert_eq!(all.data["sections"][1]["breakType"], "continuous");
        assert_eq!(all.data["hyperlinks"][0]["target"], "https://example.com");
        assert_eq!(all.data["hyperlinks"][1]["target"], "#BmOne");
        assert_eq!(all.data["footnotes"][0]["preview"], "First foot");
        assert_eq!(all.data["endnotes"][1]["preview"], "Second end");
        assert_eq!(all.data["comments"][0]["author"], "Alice");
        assert_eq!(all.data["fields"][0]["kind"], "simple");
        assert_eq!(all.data["fields"][0]["instruction"], "PAGE");
        assert_eq!(all.data["fields"][1]["kind"], "complex");
        assert_eq!(all.data["fields"][1]["instruction"], "DATE");
        assert_eq!(all.data["fields"][2]["instruction"], "AUTHOR");
    }

    fn assert_rich_objects_filters_and_limit(s: &mut EditorSession) {
        let cats = [
            "tables",
            "images",
            "bookmarks",
            "sections",
            "hyperlinks",
            "footnotes",
            "endnotes",
            "comments",
            "fields",
        ];
        for wanted in cats {
            let filtered = exec(s, "doc.listObjects", json!({ "kind": wanted })).unwrap();
            assert_eq!(filtered.data["truncated"], false);
            for c in cats {
                let len = filtered.data[c].as_array().unwrap().len();
                assert_eq!(len >= 2, c == wanted, "category `{c}` for `{wanted}`");
            }
            assert_eq!(filtered.data["counts"]["tables"], 2);
        }
        let limited = exec(s, "doc.listObjects", json!({ "limit": 1 })).unwrap();
        assert_eq!(limited.data["truncated"], true);
        for c in cats {
            assert_eq!(limited.data[c].as_array().unwrap().len(), 1);
        }
        assert_eq!(limited.data["counts"]["fields"], 3);
    }

    #[test]
    fn doc_list_objects_covers_all_object_types_kind_filters_and_limit() {
        let mut s = build_rich_objects_session();
        assert_rich_objects_all(&mut s);
        assert_rich_objects_filters_and_limit(&mut s);
        assert!(exec(&mut s, "doc.listObjects", json!({ "kind": "unknown" })).is_err());
        assert!(exec(&mut s, "doc.listObjects", json!({ "extra": 1 })).is_err());
        assert!(exec(&mut s, "doc.getProperties", json!({ "extra": 1 })).is_err());
        let props = exec(&mut s, "doc.getProperties", json!({})).unwrap();
        assert_eq!(props.data["stats"]["tables"], 2);
        assert_eq!(props.data["stats"]["images"], 2);
    }

    #[test]
    fn cross_reference_targets_enumerates_all_kinds_and_filters() {
        let mut s = build_rich_objects_session();
        let p0 = s.store().body().index().paragraphs()[0];
        s.transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p0,
                    properties: vec![rocx_store::OoxmlProperty::val("pStyle", "Heading1")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::InsertCaption {
                    anchor_paragraph_id: p0,
                    label: "Figure".to_owned(),
                    text: "System Diagram".to_owned(),
                    separator: ": ".to_owned(),
                    position: rocx_store::CaptionPosition::Below,
                    include_chapter_level: None,
                    bookmark_name: Some("_RefCapFig1".to_owned()),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();

        let all = exec(&mut s, "doc.crossReferenceTargets", json!({})).expect("all targets");
        assert!(!all.changed);
        let all_arr = all.data["targets"].as_array().unwrap();
        assert!(all_arr.iter().any(|t| t["targetKind"] == "heading"));
        assert!(
            all_arr
                .iter()
                .any(|t| t["targetKind"] == "bookmark" && t["bookmark"] == "BmOne")
        );
        assert!(
            all_arr
                .iter()
                .any(|t| t["targetKind"] == "caption" && t["label"] == "Figure")
        );
        assert!(all_arr.iter().any(|t| t["targetKind"] == "footnote"));
        assert!(all_arr.iter().any(|t| t["targetKind"] == "endnote"));

        let caps = exec(
            &mut s,
            "doc.crossReferenceTargets",
            json!({ "targetKind": "caption", "label": "figure" }),
        )
        .unwrap();
        let cap_arr = caps.data["targets"].as_array().unwrap();
        assert_eq!(cap_arr.len(), 1);
        assert_eq!(cap_arr[0]["bookmark"], "_RefCapFig1");

        let no_tbl = exec(
            &mut s,
            "doc.crossReferenceTargets",
            json!({ "targetKind": "caption", "label": "Table" }),
        )
        .unwrap();
        assert!(no_tbl.data["targets"].as_array().unwrap().is_empty());

        assert!(
            exec(
                &mut s,
                "doc.crossReferenceTargets",
                json!({ "targetKind": "invalid" })
            )
            .is_err()
        );
        assert!(exec(&mut s, "doc.crossReferenceTargets", json!({ "unknown": 1 })).is_err());
    }
}
