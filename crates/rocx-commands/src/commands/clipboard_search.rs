//! Built-in command handlers for clipboard operations, Find/Replace, and Word Count.

use std::collections::BTreeMap;

use rocx_contracts::{FindMatchMode, FindScope, WordCountMethod};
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
    replace_match, word_count_with_method,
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
    reject_unknown_keys(map, &["includeNotes", "includeFootnotesEndnotes", "method"])?;
    let include_notes = opt_bool(map, "includeNotes")?
        .or(opt_bool(map, "includeFootnotesEndnotes")?)
        .unwrap_or(true);
    let method = match opt_str(map, "method")? {
        Some(raw) => WordCountMethod::parse_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported word count method `{raw}`"))
        })?,
        None => session.word_count_method(),
    };
    let stats = word_count_with_method(session, include_notes, method);
    Ok((false, serde_json::to_value(stats)?))
}

#[cfg(test)]
mod tests;
