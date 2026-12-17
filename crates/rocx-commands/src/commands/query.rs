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

mod doc_selection;
use self::doc_selection::{
    can_always, clip_runs_array_to_budget, exec_doc_get_outline, exec_doc_get_selection,
    exec_doc_get_tables, exec_doc_get_text, exec_doc_list_commands, exec_doc_set_selection,
    exec_font_capabilities, json_escaped_char_len, parse_opt_story_scope, resolve_story,
    serialized_json_bytes, truncate_to_json_bytes,
};

mod table_row_cells;
use self::table_row_cells::{
    append_projected_table, build_style_heading_fallbacks, collect_cell_summary,
    collect_paragraph_runs, enclosing_paragraph_id, extract_drawing_name_and_alt,
    find_first_paragraph_in, handle_body_scan_element, resolve_para_for_mode,
    resolve_paragraph_heading_level, slice_utf16_span,
};

mod doc_list_objects;
pub(crate) use self::doc_list_objects::collect_document_object_inventory;
use self::doc_list_objects::{
    exec_doc_cross_reference_targets, exec_doc_get_properties, exec_doc_list_objects,
};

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

const QUERY_ENVELOPE_RESERVE_BYTES: usize = 256;
const TEXT_ENVELOPE_RESERVE_BYTES: usize = 512;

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

#[cfg(test)]
mod tests;
