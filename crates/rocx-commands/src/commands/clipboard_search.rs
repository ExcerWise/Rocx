//! Built-in command handlers for clipboard operations, Find/Replace, and Word Count.

use std::collections::BTreeMap;

use rocx_contracts::{FindMatchMode, FindScope};
use rocx_layout::CaretPosition;
use rocx_store::{StoreRejection, TransactionOptions};
use serde_json::{Map, Value, json};

use super::{
    RegisteredCommand, check_selection_editable, enabled_state, localized_disabled,
    localized_reason, obj_or_empty, opt_bool, opt_str, register_cmd, reject_unknown_keys,
};
use crate::clipboard::{
    ClipboardPayload, PasteMode, clear_table_cells_contents, decode_bounded_base64_labeled,
    export_selection_to_clipboard, import_clipboard_payload_changed,
};
use crate::error::CommandError;
use crate::limits::MAX_CLIPBOARD_IMAGE_BYTES;
use crate::search::{
    FindFormatFilter, FindOptions, ReplaceFormatSpec, find_all_bounded, find_next, replace_all,
    replace_match, word_count_with_options,
};
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(entries, "edit.copy", false, false, can_copy, exec_copy);
    register_cmd(entries, "edit.cut", true, false, can_cut, exec_cut);
    register_cmd(entries, "edit.paste", true, false, can_edit_doc, exec_paste);
    register_cmd(
        entries,
        "edit.pasteMergeFormatting",
        true,
        false,
        can_edit_doc,
        exec_paste_merge_formatting,
    );
    register_cmd(entries, "doc.find", false, false, can_always, exec_find);
    register_cmd(
        entries,
        "doc.replace",
        true,
        false,
        can_edit_doc,
        exec_replace,
    );
    register_cmd(
        entries,
        "doc.replaceAll",
        true,
        false,
        can_edit_doc,
        exec_replace_all,
    );
    register_cmd(
        entries,
        "doc.wordCount",
        false,
        false,
        can_always,
        exec_word_count,
    );
}

fn can_always(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn can_edit_doc(session: &EditorSession) -> super::CanExecuteState {
    match check_selection_editable(session) {
        Some(key) => localized_disabled(session, key),
        None => enabled_state(false),
    }
}

fn has_copyable_selection(session: &EditorSession) -> bool {
    let sel = session.selection();
    !sel.is_collapsed() || sel.selected_drawing().is_some()
}

fn can_copy(session: &EditorSession) -> super::CanExecuteState {
    if has_copyable_selection(session) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_cut(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.is_tracked_authoring()
        && session.selection().selected_drawing().is_some()
        && session.selection().is_caret_collapsed()
    {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    if has_copyable_selection(session) {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn exec_copy(session: &mut EditorSession, _params: &Value) -> Result<(bool, Value), CommandError> {
    if !has_copyable_selection(session) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.unavailable"),
        )));
    }
    let payload = export_selection_to_clipboard(session)?;
    session.set_last_clipboard(Some(payload.clone()));
    Ok((false, serde_json::to_value(payload)?))
}

fn exec_cut(session: &mut EditorSession, _params: &Value) -> Result<(bool, Value), CommandError> {
    if session.ime().active().is_some() {
        let _ = session.commit_ime_composition(None)?;
    }
    if !has_copyable_selection(session) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.unavailable"),
        )));
    }

    if session.selection().selected_drawing().is_some()
        && session.selection().is_caret_collapsed()
        && session.is_tracked_authoring()
    {
        return Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported,
        ));
    }

    let payload = export_selection_to_clipboard(session)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();

    if let Some(drawing_id) = session.selection().selected_drawing()
        && session.selection().is_caret_collapsed()
    {
        let op = super::structure::delete_selected_drawing_or_embedded_op(session, drawing_id);
        session.transact_story(story, [op], TransactionOptions::interactive())?;
        let mut next_sel = session.selection().clone();
        next_sel.set_selected_drawing(None);
        session.set_selection(next_sel)?;
    } else if !session.selection().table_cells().is_empty() {
        let cells = session.selection().table_cells().to_vec();
        clear_table_cells_contents(session, &story, &cells)?;
        let next_sel = session.selection().clone();
        session.set_selection(next_sel)?;
    } else {
        let (target_para, proj_off) =
            session.delete_non_collapsed_for_current_mode(&story, &ordered)?;
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: target_para,
                utf16_offset: proj_off,
            },
        ))?;
    }

    session.set_last_clipboard(Some(payload.clone()));
    Ok((true, serde_json::to_value(payload)?))
}

fn exec_paste_with_mode(
    session: &mut EditorSession,
    params: &Value,
    mode: PasteMode,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if let Some(external) = parse_external_clipboard_payload(map)? {
        let changed = import_clipboard_payload_changed(session, &external, mode)?;
        return Ok((changed, json!({ "pasted": changed, "mode": mode })));
    }
    let Some(payload) = session.last_clipboard_arc() else {
        return Ok((false, json!({ "pasted": false, "mode": mode })));
    };
    let changed = import_clipboard_payload_changed(session, &payload, mode)?;
    Ok((changed, json!({ "pasted": changed, "mode": mode })))
}

fn exec_paste(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let mode = parse_paste_mode(opt_str(map, "mode")?)?;
    exec_paste_with_mode(session, params, mode)
}

fn exec_paste_merge_formatting(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_paste_with_mode(session, params, PasteMode::MergeFormatting)
}

fn parse_paste_mode(raw: Option<&str>) -> Result<PasteMode, CommandError> {
    match raw {
        None | Some("keepSourceFormatting" | "keepSource") => Ok(PasteMode::KeepSourceFormatting),
        Some("mergeFormatting") => Ok(PasteMode::MergeFormatting),
        Some("keepTextOnly" | "plainText") => Ok(PasteMode::KeepTextOnly),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported paste mode `{other}`"
        ))),
    }
}

fn parse_external_clipboard_payload(
    map: &Map<String, Value>,
) -> Result<Option<ClipboardPayload>, CommandError> {
    let has_any = [
        "plainText",
        "plain_text",
        "wordHtml",
        "word_html",
        "ooxmlFragment",
        "ooxml_fragment",
        "pngBytes",
        "png_bytes",
        "pngBase64",
    ]
    .iter()
    .any(|k| map.contains_key(*k));
    if !has_any {
        return Ok(None);
    }

    let plain_text = opt_str(map, "plainText")?
        .or(opt_str(map, "plain_text")?)
        .map(ToOwned::to_owned);
    let word_html = opt_str(map, "wordHtml")?
        .or(opt_str(map, "word_html")?)
        .map(ToOwned::to_owned);
    let ooxml_fragment = opt_str(map, "ooxmlFragment")?
        .or(opt_str(map, "ooxml_fragment")?)
        .map(ToOwned::to_owned);
    let png_bytes = parse_png_bytes_param(map)?;

    Ok(Some(ClipboardPayload {
        plain_text,
        word_html,
        ooxml_fragment,
        png_bytes,
    }))
}

fn parse_png_bytes_param(map: &Map<String, Value>) -> Result<Option<Vec<u8>>, CommandError> {
    if let Some(raw) = map.get("pngBytes").or_else(|| map.get("png_bytes"))
        && !raw.is_null()
    {
        let arr = raw
            .as_array()
            .ok_or_else(|| CommandError::BadRequest("`pngBytes` must be byte array".to_owned()))?;
        if arr.len() > MAX_CLIPBOARD_IMAGE_BYTES {
            return Err(CommandError::PayloadTooLarge(format!(
                "pngBytes exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
            )));
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let b = item
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| {
                    CommandError::BadRequest("`pngBytes` must contain u8 values".to_owned())
                })?;
            out.push(b);
        }
        return Ok(Some(out));
    }

    if let Some(b64) = opt_str(map, "pngBase64")? {
        let bytes = decode_bounded_base64_labeled(b64, MAX_CLIPBOARD_IMAGE_BYTES, "pngBase64")?;
        return Ok(Some(bytes));
    }

    Ok(None)
}

fn parse_find_match_mode(map: &Map<String, Value>) -> Result<FindMatchMode, CommandError> {
    match opt_str(map, "matchMode")? {
        None => Ok(FindMatchMode::Literal),
        Some("literal" | "Literal") => Ok(FindMatchMode::Literal),
        Some("regex" | "Regex") => Ok(FindMatchMode::Regex),
        Some("wildcard" | "Wildcard") => Ok(FindMatchMode::Wildcard),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported matchMode `{other}`"
        ))),
    }
}

fn parse_find_scope(map: &Map<String, Value>) -> Result<FindScope, CommandError> {
    match opt_str(map, "scope")? {
        None => Ok(FindScope::ActiveStory),
        Some("activeStory" | "ActiveStory" | "active_story") => Ok(FindScope::ActiveStory),
        Some("allStories" | "AllStories" | "all_stories") => Ok(FindScope::AllStories),
        Some("comments" | "Comments") => Ok(FindScope::Comments),
        Some("documentAndComments" | "DocumentAndComments" | "document_and_comments") => {
            Ok(FindScope::DocumentAndComments)
        }
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported scope `{other}`"
        ))),
    }
}

fn parse_opt_find_format(
    map: &Map<String, Value>,
) -> Result<Option<FindFormatFilter>, CommandError> {
    let Some(raw) = map.get("findFormat") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    if !raw.is_object() {
        return Err(CommandError::BadRequest(
            "`findFormat` must be an object or null".to_owned(),
        ));
    }
    let parsed: FindFormatFilter = serde_json::from_value(raw.clone())
        .map_err(|err| CommandError::BadRequest(format!("invalid `findFormat`: {err}")))?;
    parsed.validate()?;
    Ok(Some(parsed))
}

fn parse_opt_replace_format(
    map: &Map<String, Value>,
) -> Result<Option<ReplaceFormatSpec>, CommandError> {
    let Some(raw) = map.get("replaceFormat") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    if !raw.is_object() {
        return Err(CommandError::BadRequest(
            "`replaceFormat` must be an object or null".to_owned(),
        ));
    }
    let parsed: ReplaceFormatSpec = serde_json::from_value(raw.clone())
        .map_err(|err| CommandError::BadRequest(format!("invalid `replaceFormat`: {err}")))?;
    parsed.validate()?;
    Ok(Some(parsed))
}

fn parse_find_query_and_options(
    map: &Map<String, Value>,
) -> Result<(String, FindOptions), CommandError> {
    let find_format = parse_opt_find_format(map)?;
    let replace_format = parse_opt_replace_format(map)?;
    let has_format = find_format.as_ref().is_some_and(|f| !f.is_empty());
    let query = match opt_str(map, "query")?.or(opt_str(map, "pattern")?) {
        Some(q) => q.to_owned(),
        None if has_format => String::new(),
        None => {
            return Err(CommandError::BadRequest(
                "missing required string `query`".to_owned(),
            ));
        }
    };
    let comment_author = opt_str(map, "commentAuthor")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let options = FindOptions {
        match_case: opt_bool(map, "matchCase")?.unwrap_or(false),
        whole_word: opt_bool(map, "wholeWord")?.unwrap_or(false),
        wrap: opt_bool(map, "wrap")?.unwrap_or(true),
        story: None,
        match_mode: parse_find_match_mode(map)?,
        scope: parse_find_scope(map)?,
        find_format,
        replace_format,
        comment_author,
    };
    Ok((query, options))
}

fn parse_replacement_param<'a>(
    map: &'a Map<String, Value>,
    options: &FindOptions,
) -> Result<&'a str, CommandError> {
    let has_replace_format = options
        .replace_format
        .as_ref()
        .is_some_and(|f| !f.is_empty());
    match opt_str(map, "replacement")?.or(opt_str(map, "replaceText")?) {
        Some(r) => Ok(r),
        None if has_replace_format => Ok(""),
        None => Err(CommandError::BadRequest(
            "missing required string `replacement`".to_owned(),
        )),
    }
}

fn select_find_match(session: &mut EditorSession, hit: &crate::search::FindMatch) {
    if let Some(ref cid) = hit.comment_id {
        session.set_active_comment_id(Some(cid.clone()));
        return;
    }
    session.set_active_comment_id(None);
    let start_u32 = u32::try_from(hit.start_utf16).unwrap_or(u32::MAX);
    let end_u32 = u32::try_from(hit.end_utf16).unwrap_or(u32::MAX);
    if let Ok(sel) = DocumentSelection::new(
        hit.story.clone(),
        CaretPosition {
            part_id: hit.part_id.clone(),
            paragraph_id: hit.paragraph_id,
            utf16_offset: start_u32,
        },
        CaretPosition {
            part_id: hit.part_id.clone(),
            paragraph_id: hit.paragraph_id,
            utf16_offset: end_u32,
        },
    ) {
        let _ = session.set_selection(sel);
    }
}

fn exec_find(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "query",
            "pattern",
            "matchCase",
            "wholeWord",
            "wrap",
            "selectMatch",
            "matchMode",
            "scope",
            "findFormat",
            "replaceFormat",
            "commentAuthor",
        ],
    )?;
    let (query, options) = parse_find_query_and_options(map)?;
    let select_match = opt_bool(map, "selectMatch")?.unwrap_or(true);
    let (matches, truncated) = find_all_bounded(session, &query, &options)?;
    let next = find_next(session, &query, &options)?;
    if select_match && let Some(hit) = &next {
        select_find_match(session, hit);
    }
    Ok((
        false,
        json!({
            "matches": matches,
            "totalMatches": matches.len(),
            "truncated": truncated,
            "currentMatch": next,
        }),
    ))
}

fn exec_replace(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "query",
            "pattern",
            "replacement",
            "replaceText",
            "matchCase",
            "wholeWord",
            "wrap",
            "selectNext",
            "matchMode",
            "scope",
            "findFormat",
            "replaceFormat",
            "commentAuthor",
        ],
    )?;
    let (query, options) = parse_find_query_and_options(map)?;
    let replacement = parse_replacement_param(map, &options)?;
    let select_next = opt_bool(map, "selectNext")?.unwrap_or(true);

    let replaced = replace_match(session, &query, replacement, &options)?;
    let next = if replaced.is_some() {
        let next_hit = find_next(session, &query, &options)?;
        if select_next && let Some(hit) = &next_hit {
            select_find_match(session, hit);
        }
        next_hit
    } else {
        None
    };

    let changed = replaced.is_some();
    Ok((
        changed,
        json!({
            "replaced": changed,
            "replacedMatch": replaced,
            "nextMatch": next,
        }),
    ))
}

fn exec_replace_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "query",
            "pattern",
            "replacement",
            "replaceText",
            "matchCase",
            "wholeWord",
            "wrap",
            "matchMode",
            "scope",
            "findFormat",
            "replaceFormat",
            "commentAuthor",
        ],
    )?;
    let (query, options) = parse_find_query_and_options(map)?;
    let replacement = parse_replacement_param(map, &options)?;
    let report = replace_all(session, &query, replacement, &options)?;
    Ok((report.replaced_count > 0, serde_json::to_value(report)?))
}

fn exec_word_count(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["includeNotes", "includeFootnotesEndnotes"])?;
    let include_notes = opt_bool(map, "includeNotes")?
        .or(opt_bool(map, "includeFootnotesEndnotes")?)
        .unwrap_or(true);
    let stats = word_count_with_options(session, include_notes);
    Ok((false, serde_json::to_value(stats)?))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::CommandId;
    use rocx_layout::CaretPosition;
    use rocx_store::{NodeKind, OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp};
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::error::CommandError;
    use crate::limits::MAX_CLIPBOARD_IMAGE_BYTES;
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn exec_cut_normalizes_selection_after_drawing_and_table_cell_cuts() {
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        // 1. Cut drawing while collapsed caret sits at paragraph end (offset 1 -> clamps to 0).
        let change = session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 0,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: TINY_PNG.to_vec(),
                    name: "Pic".to_owned(),
                    alt_text: None,
                    anchor: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert drawing");
        let drawing_id = *change
            .created_nodes
            .iter()
            .find(|&&id| {
                rocx_store::ops::find_element_in_part(session.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Drawing)
            })
            .expect("drawing");
        let mut draw_sel = DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 1,
            },
        );
        draw_sel.set_selected_drawing(Some(drawing_id));
        session.set_selection(draw_sel).expect("select drawing");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.cut").unwrap(),
                json!({}),
            ))
            .expect("cut drawing");
        assert!(session.selection().selected_drawing().is_none());
        assert_eq!(session.selection().focus().utf16_offset, 0);

        // 2. Cut table cells while anchor/focus sit at non-zero offsets -> clamp to 0.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTable {
                    anchor_block_id: p0,
                    insert_after: true,
                    rows: 1,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert table");
        let paras = session.store().body().index().paragraphs().to_vec();
        let c0_p = paras[1];
        let c1_p = paras[2];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: c0_p,
                        offset: 0,
                        text: "Left".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: c1_p,
                        offset: 0,
                        text: "Right".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("fill cells");

        let tbl_id = session.store().body().index().tables()[0];
        let tbl = rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id)
            .expect("table");
        let tc_ids: Vec<_> = tbl
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .flat_map(|tr| {
                tr.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
            })
            .filter(|e| e.kind == NodeKind::TableCell)
            .map(|tc| tc.id)
            .collect();
        let mut cell_sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: c0_p,
                utf16_offset: 4,
            },
            CaretPosition {
                part_id,
                paragraph_id: c1_p,
                utf16_offset: 5,
            },
        )
        .expect("range");
        cell_sel.set_table_cells(tc_ids);
        session.set_selection(cell_sel).expect("select cells");

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.cut").unwrap(),
                json!({}),
            ))
            .expect("cut cells");
        assert_eq!(session.selection().anchor().utf16_offset, 0);
        assert_eq!(session.selection().focus().utf16_offset, 0);
    }

    #[test]
    fn paste_rejects_oversized_png_base64_before_decoding() {
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");
        let max_b64 = MAX_CLIPBOARD_IMAGE_BYTES.div_ceil(3).saturating_mul(4);
        let oversized = format!("  {}  ", "A".repeat(max_b64 + 1));
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.paste").unwrap(),
                json!({ "pngBase64": oversized }),
            ))
            .unwrap_err();
        assert!(matches!(err, CommandError::PayloadTooLarge(_)));
    }

    #[test]
    fn paste_merge_formatting_and_mode_aliases_work() {
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");

        for mode in [
            "keepSource",
            "keepSourceFormatting",
            "mergeFormatting",
            "plainText",
            "keepTextOnly",
        ] {
            let outcome = session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.paste").unwrap(),
                    json!({ "mode": mode, "plainText": "Hello" }),
                ))
                .unwrap_or_else(|e| panic!("mode `{mode}` failed: {e}"));
            assert!(outcome.changed);
        }

        let merge_alias = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.pasteMergeFormatting").unwrap(),
                json!({ "plainText": "Merged" }),
            ))
            .expect("edit.pasteMergeFormatting command works");
        assert!(merge_alias.changed);
    }

    #[test]
    fn find_replace_commands_support_regex_formatting_comments_and_reject_bad_options() {
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Item 42 boldword".to_owned(),
                    },
                    TreeDocOp::SetRunProperties {
                        paragraph_id: p0,
                        start: 8,
                        end: 16,
                        properties: vec![rocx_store::OoxmlProperty::flag("b")],
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "1".to_owned(),
                        para_id: "00000030".to_owned(),
                        author: "Alice".to_owned(),
                        initials: "AL".to_owned(),
                        date: "2026-11-26T00:00:00Z".to_owned(),
                        text: "Review alpha".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 0,
                        end: 4,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup");

        // 1. Regex find & replace via doc.find / doc.replaceAll.
        let found = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({
                    "query": r"([A-Za-z]+)\s+(\d+)",
                    "matchMode": "regex",
                    "scope": "activeStory"
                }),
            ))
            .expect("doc.find regex");
        assert_eq!(found.data["totalMatches"], 1);
        assert_eq!(found.data["matches"][0]["captures"], json!(["Item", "42"]));

        // 2. Empty query + findFormat + omitted replacement with replaceFormat (format-only).
        let fmt_found = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({
                    "query": "",
                    "findFormat": { "bold": true }
                }),
            ))
            .expect("doc.find format-only");
        assert_eq!(fmt_found.data["totalMatches"], 1);
        assert_eq!(fmt_found.data["matches"][0]["matchedText"], "boldword");

        let fmt_rep = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replaceAll").unwrap(),
                json!({
                    "findFormat": { "bold": true },
                    "replaceFormat": { "italic": true }
                }),
            ))
            .expect("doc.replaceAll format-only with omitted replacement");
        assert_eq!(fmt_rep.data["replacedCount"], 1);

        // 3. Comment search & replace updates active_comment_id cleanly.
        let c_found = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({
                    "query": "alpha",
                    "scope": "comments",
                    "commentAuthor": "Alice"
                }),
            ))
            .expect("doc.find comments");
        assert_eq!(c_found.data["totalMatches"], 1);
        assert_eq!(session.active_comment_id(), Some("1"));

        let c_rep = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replace").unwrap(),
                json!({
                    "query": "alpha",
                    "replacement": "beta",
                    "scope": "comments"
                }),
            ))
            .expect("doc.replace comment");
        assert_eq!(c_rep.data["replaced"], true);

        // 4. Reject unknown keys, malformed options, and missing replacement without replaceFormat.
        for bad_params in [
            json!({ "query": "x", "unknownOption": true }),
            json!({ "query": "x", "matchMode": "fuzzy" }),
            json!({ "query": "x", "scope": "margins" }),
            json!({ "query": "", "findFormat": {} }),
            json!({ "query": "x", "findFormat": "bold" }),
            json!({ "query": "x", "findFormat": { "unknownStyle": true } }),
            json!({ "query": "x", "replaceFormat": { "fontSizePt": -4.0 } }),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("doc.find").unwrap(),
                    bad_params,
                ))
                .expect_err("must reject invalid doc.find params");
            assert!(matches!(err, CommandError::BadRequest(_)));
        }

        let missing_repl = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replace").unwrap(),
                json!({ "query": "Item" }),
            ))
            .expect_err("missing replacement without replaceFormat must fail");
        assert!(matches!(missing_repl, CommandError::BadRequest(_)));
    }

    #[test]
    fn doc_replace_commands_allow_comments_scope_under_comments_protection_and_step_doc_and_comments()
     {
        use rocx_store::{DocumentProtectionEdit, LifecycleOp, StoreRejection, list_comments};

        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
                .expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Body token".to_owned(),
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "1".to_owned(),
                        para_id: "00000050".to_owned(),
                        author: "Alice".to_owned(),
                        initials: "AL".to_owned(),
                        date: "2026-11-26T00:00:00Z".to_owned(),
                        text: "Comment one token".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 0,
                        end: 4,
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "2".to_owned(),
                        para_id: "00000051".to_owned(),
                        author: "Bob".to_owned(),
                        initials: "BB".to_owned(),
                        date: "2026-11-26T00:01:00Z".to_owned(),
                        text: "Comment two token".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 5,
                        end: 10,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup body and comments");

        // 1. Stepping doc.find with DocumentAndComments walks Body -> Comment 1 -> Comment 2 -> wraps to Body (clearing active_comment_id).
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .expect("caret at 0");
        let step1 = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({ "query": "token", "scope": "documentAndComments" }),
            ))
            .expect("step1 body");
        assert!(step1.data["currentMatch"]["commentId"].is_null());
        assert!(session.active_comment_id().is_none());

        let step2 = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({ "query": "token", "scope": "documentAndComments" }),
            ))
            .expect("step2 comment 1");
        assert_eq!(step2.data["currentMatch"]["commentId"], "1");
        assert_eq!(session.active_comment_id(), Some("1"));

        let step3 = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({ "query": "token", "scope": "documentAndComments" }),
            ))
            .expect("step3 comment 2");
        assert_eq!(step3.data["currentMatch"]["commentId"], "2");
        assert_eq!(session.active_comment_id(), Some("2"));

        let step4 = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.find").unwrap(),
                json!({ "query": "token", "scope": "documentAndComments" }),
            ))
            .expect("step4 wraps to body");
        assert!(step4.data["currentMatch"]["commentId"].is_null());
        assert!(session.active_comment_id().is_none());

        // 2. Under DocumentProtectionEdit::Comments, can_execute remains disabled for doc.replace / doc.replaceAll,
        // and non-comments scopes reject with DocumentProtected, while scope: "comments" succeeds!
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::Comments,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable Comments protection");

        assert_eq!(
            session
                .can_execute(&CommandId::new("doc.replace").unwrap())
                .reason_key,
            Some("disabledReason.viewing")
        );
        assert_eq!(
            session
                .can_execute(&CommandId::new("doc.replaceAll").unwrap())
                .reason_key,
            Some("disabledReason.viewing")
        );

        for blocked_params in [
            json!({ "query": "token", "replacement": "X" }),
            json!({ "query": "token", "replacement": "X", "scope": "activeStory" }),
            json!({ "query": "token", "replacement": "X", "scope": "allStories" }),
            json!({ "query": "token", "replacement": "X", "scope": "documentAndComments" }),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("doc.replaceAll").unwrap(),
                    blocked_params,
                ))
                .expect_err("non-comments scope must reject under Comments protection");
            assert!(matches!(
                err,
                CommandError::Rejected(StoreRejection::DocumentProtected)
            ));
        }

        let c_rep = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replace").unwrap(),
                json!({
                    "query": "token",
                    "replacement": "ONE",
                    "scope": "comments"
                }),
            ))
            .expect("doc.replace scope=comments allowed under Comments protection");
        assert_eq!(c_rep.data["replaced"], true);
        assert_eq!(list_comments(session.package())[0].text, "Comment one ONE");

        let c_rep_all = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replaceAll").unwrap(),
                json!({
                    "query": "token",
                    "replacement": "ALL",
                    "scope": "Comments"
                }),
            ))
            .expect("doc.replaceAll scope=Comments allowed under Comments protection");
        assert_eq!(c_rep_all.data["replacedCount"], 1);
        assert_eq!(list_comments(session.package())[1].text, "Comment two ALL");

        // 3. ReadOnly protection still strictly rejects scope: "comments".
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable ReadOnly protection");
        let ro_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.replaceAll").unwrap(),
                json!({ "query": "ONE", "replacement": "NO", "scope": "comments" }),
            ))
            .expect_err("ReadOnly must reject scope=comments");
        assert!(matches!(
            ro_err,
            CommandError::Rejected(StoreRejection::DocumentProtected)
        ));
    }
}
