//! Android IME, touch/handle selection, hardware keyboard shortcuts, clipboard, context menu,
//! and image insertion bridges over [`EditorSession`].

use rocx_app_core::canvas_interaction::{
    build_context_menu_snapshot, extend_selection_during_drag, hit_test_and_select_at_page_point,
    hit_test_drawing_at_page_point, is_page_point_inside_active_selection, select_drawing_at_hit,
    select_paragraph_at_page_point, select_word_at_page_point,
};
use rocx_app_core::ime::DocumentImeController;
use rocx_commands::{
    ClipboardPayload, CommandRequest, DocumentSelection, EditorSession, KeyCode, KeyModifiers,
    KeyPlatform, PasteMode, export_selection_to_clipboard, import_clipboard_payload,
    lookup_shortcut,
};
use rocx_contracts::CommandId;
use rocx_proof::ProofCategory;
use serde_json::{Value, json};

use crate::error::AndroidFfiError;

/// Page-point rectangle returned across UniFFI for selection highlights and virtual nodes.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidPageRect {
    /// Zero-based page index.
    pub page_index: u32,
    /// Left edge X coordinate in typographic points.
    pub left_pt: f64,
    /// Top edge Y coordinate in typographic points.
    pub top_pt: f64,
    /// Rectangle width in typographic points.
    pub width_pt: f64,
    /// Rectangle height in typographic points.
    pub height_pt: f64,
}

/// Complete caret, selection geometry, UTF-16 offsets, and IME composing span snapshot.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AndroidSelectionState {
    /// `true` when a non-collapsed text range, table cell, drawing, or SDT is selected.
    pub has_selection: bool,
    /// Zero-based page index containing the active caret.
    pub caret_page_index: u32,
    /// Visual caret X coordinate in page points.
    pub caret_x_pt: f64,
    /// Visual caret top Y coordinate in page points.
    pub caret_top_pt: f64,
    /// Visual caret height in page points.
    pub caret_height_pt: f64,
    /// Selection highlight rectangles in page-point coordinates.
    pub selection_rects: Vec<AndroidPageRect>,
    /// Selection start UTF-16 code-unit offset inside the focus paragraph.
    pub utf16_start: u32,
    /// Selection end UTF-16 code-unit offset inside the focus paragraph.
    pub utf16_end: u32,
    /// Active IME composing span start UTF-16 offset, if composing.
    pub composing_start: Option<u32>,
    /// Active IME composing span end UTF-16 offset, if composing.
    pub composing_end: Option<u32>,
    /// Projected plain text covered by the active selection (empty when collapsed).
    pub selected_text: String,
}

/// Multi-representation clipboard payload marshaled between Android `ClipboardManager` and `Rocx`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClipboardData {
    /// Normalized UTF-8 plain text (`""` when absent).
    pub plain_text: String,
    /// Optional Word/HTML fragment representation.
    pub html: Option<String>,
    /// Optional PNG image bytes when copying or pasting an image.
    pub image_png: Option<Vec<u8>>,
}

pub(crate) fn selection_state(
    session: &mut EditorSession,
) -> Result<AndroidSelectionState, AndroidFfiError> {
    let _ = session.ensure_layout()?;
    let caret = session.caret_rect()?;
    let (caret_page_index, caret_x_pt, caret_top_pt, caret_height_pt) = match caret {
        Some(rect) => (
            u32::try_from(rect.page_index).unwrap_or(u32::MAX),
            rect.x_pt,
            rect.top_pt,
            rect.height_pt,
        ),
        None => (0, 0.0, 0.0, 12.0),
    };

    let selection_rects = session
        .selection_rects()?
        .into_iter()
        .map(|sr| AndroidPageRect {
            page_index: u32::try_from(sr.page_index).unwrap_or(u32::MAX),
            left_pt: sr.rect.x0,
            top_pt: sr.rect.y0,
            width_pt: sr.rect.width(),
            height_pt: sr.rect.height(),
        })
        .collect();

    let (utf16_start, utf16_end) = DocumentImeController::selected_text_range(session)
        .map_or((0, 0), |r| (to_u32(r.range.start), to_u32(r.range.end)));
    let (composing_start, composing_end) = DocumentImeController::marked_text_range(session)
        .map_or((None, None), |r| {
            (Some(to_u32(r.start)), Some(to_u32(r.end)))
        });

    let has_selection = !session.selection().is_collapsed();
    let selected_text = if !session.selection().is_caret_collapsed() {
        export_selection_to_clipboard(session)
            .ok()
            .and_then(|payload| payload.plain_text)
            .unwrap_or_default()
    } else {
        String::new()
    };

    Ok(AndroidSelectionState {
        has_selection,
        caret_page_index,
        caret_x_pt,
        caret_top_pt,
        caret_height_pt,
        selection_rects,
        utf16_start,
        utf16_end,
        composing_start,
        composing_end,
        selected_text,
    })
}

pub(crate) fn ime_text_for_range(
    session: &EditorSession,
    start_utf16: u32,
    end_utf16: u32,
) -> String {
    let mut adjusted = None;
    DocumentImeController::text_for_range(
        session,
        start_utf16 as usize..end_utf16 as usize,
        &mut adjusted,
    )
    .unwrap_or_default()
}

pub(crate) fn ime_replace_range(
    session: &mut EditorSession,
    start_utf16: u32,
    end_utf16: u32,
    text: &str,
) -> Result<(), AndroidFfiError> {
    let lo = start_utf16.min(end_utf16) as usize;
    let hi = start_utf16.max(end_utf16) as usize;
    let _ = DocumentImeController::replace_text_in_range(session, Some(lo..hi), text)?;
    Ok(())
}

pub(crate) fn ime_set_composing_in_range(
    session: &mut EditorSession,
    start_utf16: u32,
    end_utf16: u32,
    text: &str,
) -> Result<(), AndroidFfiError> {
    let lo = start_utf16.min(end_utf16) as usize;
    let hi = start_utf16.max(end_utf16) as usize;
    let _ =
        DocumentImeController::replace_and_mark_text_in_range(session, Some(lo..hi), text, None)?;
    Ok(())
}

pub(crate) fn ime_finish_composing(session: &mut EditorSession) -> Result<(), AndroidFfiError> {
    if !session.ime().is_active() {
        return Ok(());
    }
    let cmd = CommandId::new("ime.commit").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
    let _ = session.execute_command(CommandRequest::new(cmd, json!({})))?;
    Ok(())
}

pub(crate) fn ime_delete_surrounding(
    session: &mut EditorSession,
    before_utf16: u32,
    after_utf16: u32,
) -> Result<(), AndroidFfiError> {
    if before_utf16 == 0 && after_utf16 == 0 {
        return Ok(());
    }
    if session.ime().is_active() {
        ime_finish_composing(session)?;
    }
    let Some(mut para_text) = DocumentImeController::active_paragraph_text(session) else {
        return Ok(());
    };
    let Some(sel) = DocumentImeController::selected_text_range(session) else {
        return Ok(());
    };

    let len_u16 = para_text.encode_utf16().count();
    let mut new_start = sel.range.start.min(len_u16);
    let mut new_end = sel.range.end.min(len_u16);
    let mut deleted_after = false;

    if after_utf16 > 0 && new_end < len_u16 {
        let raw_end = new_end.saturating_add(after_utf16 as usize).min(len_u16);
        let del_start =
            DocumentSelection::snap_to_grapheme(&para_text, to_u32(new_end), false) as usize;
        let del_end =
            DocumentSelection::snap_to_grapheme(&para_text, to_u32(raw_end), true) as usize;
        if del_end > del_start {
            let _ = DocumentImeController::replace_text_in_range(
                session,
                Some(del_start..del_end),
                "",
            )?;
            // If `new_end` lay inside a multi-UTF16 grapheme cluster, `del_start` snapped
            // backwards before `new_end` (and possibly before `new_start`), so clamp both.
            new_end = new_end.min(del_start);
            new_start = new_start.min(new_end);
            deleted_after = true;
        }
    }

    if before_utf16 > 0 && new_start > 0 {
        if deleted_after {
            let Some(updated) = DocumentImeController::active_paragraph_text(session) else {
                return Ok(());
            };
            para_text = updated;
            let updated_len = para_text.encode_utf16().count();
            new_end = new_end.min(updated_len);
            new_start = new_start.min(new_end);
        }
        let raw_start = new_start.saturating_sub(before_utf16 as usize);
        let del_start =
            DocumentSelection::snap_to_grapheme(&para_text, to_u32(raw_start), false) as usize;
        let del_end =
            DocumentSelection::snap_to_grapheme(&para_text, to_u32(new_start), false) as usize;
        if del_end > del_start {
            let _ = DocumentImeController::replace_text_in_range(
                session,
                Some(del_start..del_end),
                "",
            )?;
            let removed = del_end - del_start;
            new_start = new_start.saturating_sub(removed);
            new_end = new_end.saturating_sub(removed);
        }
    }

    let restored = if sel.reversed {
        new_end..new_start
    } else {
        new_start..new_end
    };
    let _ = DocumentImeController::set_selected_text_range(session, restored);
    Ok(())
}

pub(crate) fn ime_set_selection(
    session: &mut EditorSession,
    start_utf16: u32,
    end_utf16: u32,
) -> Result<(), AndroidFfiError> {
    if !DocumentImeController::set_selected_text_range(
        session,
        start_utf16 as usize..end_utf16 as usize,
    ) {
        return Err(AndroidFfiError::invalid_input(
            "unable to set selection range on active paragraph",
        ));
    }
    Ok(())
}

pub(crate) fn tap_select(
    session: &mut EditorSession,
    page_index: u32,
    x_pt: f64,
    y_pt: f64,
    tap_count: u32,
    extend_selection: bool,
) -> Result<AndroidSelectionState, AndroidFfiError> {
    validate_page_coords(x_pt, y_pt)?;
    if tap_count == 0 {
        return Err(AndroidFfiError::invalid_input("tap_count must be >= 1"));
    }
    if session.ime().is_active() {
        let _ = DocumentImeController::unmark_text(session);
    }

    let page_idx = page_index as usize;
    let page_pt = (x_pt, y_pt);
    if tap_count == 1
        && !extend_selection
        && let Ok(layout) = session.ensure_layout()
        && let Some(hit) = hit_test_drawing_at_page_point(layout, page_idx, page_pt)
    {
        let _ = select_drawing_at_hit(session, &hit);
        return selection_state(session);
    }

    let _ = match tap_count {
        1 => hit_test_and_select_at_page_point(session, page_idx, page_pt, extend_selection),
        2 => select_word_at_page_point(session, page_idx, page_pt),
        _ => select_paragraph_at_page_point(session, page_idx, page_pt),
    };
    selection_state(session)
}

pub(crate) fn drag_selection_handle(
    session: &mut EditorSession,
    is_start_handle: bool,
    page_index: u32,
    x_pt: f64,
    y_pt: f64,
) -> Result<AndroidSelectionState, AndroidFfiError> {
    validate_page_coords(x_pt, y_pt)?;
    let _ = session.ensure_layout()?;
    let ordered = session.ordered_selection();
    let fixed_anchor = if is_start_handle {
        ordered.end
    } else {
        ordered.start
    };
    let _ = extend_selection_during_drag(session, &fixed_anchor, page_index as usize, (x_pt, y_pt));
    selection_state(session)
}

pub(crate) fn handle_hardware_key(
    session: &mut EditorSession,
    key_name: &str,
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> Result<Option<String>, AndroidFfiError> {
    let Some(key_code) = parse_android_key_code(key_name) else {
        return Ok(None);
    };
    if session.ime().is_active() {
        if key_code == KeyCode::Escape {
            let _ = DocumentImeController::unmark_text(session);
            return Ok(Some("ime.cancel".to_owned()));
        }
        return Ok(None);
    }

    let mut mods = KeyModifiers {
        primary: false,
        ctrl,
        shift,
        alt,
        meta,
    };
    if key_code == KeyCode::Backspace && mods.shift && !mods.ctrl && !mods.alt && !mods.meta {
        mods.shift = false;
    }

    let req = lookup_shortcut(KeyPlatform::Windows, mods, key_code).or_else(|| {
        (meta && !ctrl)
            .then(|| lookup_shortcut(KeyPlatform::MacOs, mods, key_code))
            .flatten()
    });
    let Some(req) = req else {
        return Ok(None);
    };

    let cmd_str = req.command.as_str().to_owned();
    if cmd_str.starts_with("ui.") {
        return Ok(Some(cmd_str));
    }
    if !session.can_execute(&req.command).enabled {
        return Ok(None);
    }
    let _ = session.execute_command(req)?;
    Ok(Some(cmd_str))
}

pub(crate) fn copy_selection_clipboard(
    session: &mut EditorSession,
) -> Result<AndroidClipboardData, AndroidFfiError> {
    let payload = export_selection_to_clipboard(session)?;
    session.set_last_clipboard(Some(payload.clone()));
    Ok(clipboard_payload_to_android(payload))
}

pub(crate) fn cut_selection_clipboard(
    session: &mut EditorSession,
) -> Result<AndroidClipboardData, AndroidFfiError> {
    let cmd = CommandId::new("edit.cut").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
    let _ = session.execute_command(CommandRequest::new(cmd, json!({})))?;
    let payload = session.last_clipboard().cloned().unwrap_or_default();
    Ok(clipboard_payload_to_android(payload))
}

pub(crate) fn paste_clipboard(
    session: &mut EditorSession,
    data: AndroidClipboardData,
    paste_mode: &str,
) -> Result<(), AndroidFfiError> {
    let mode = parse_paste_mode(paste_mode)?;
    let payload = ClipboardPayload {
        plain_text: (!data.plain_text.is_empty()).then_some(data.plain_text),
        word_html: data.html.filter(|s| !s.is_empty()),
        ooxml_fragment: None,
        png_bytes: data.image_png.filter(|b| !b.is_empty()),
    };
    import_clipboard_payload(session, &payload, mode)?;
    Ok(())
}

pub(crate) fn context_menu_json(
    session: &mut EditorSession,
    page_index: u32,
    x_pt: f64,
    y_pt: f64,
) -> Result<String, AndroidFfiError> {
    validate_page_coords(x_pt, y_pt)?;
    let _ = session.ensure_layout()?;
    let page_idx = page_index as usize;
    let page_pt = (x_pt, y_pt);
    if !is_page_point_inside_active_selection(session, page_idx, page_pt) {
        if let Some(layout) = session.cached_layout()
            && let Some(hit) = hit_test_drawing_at_page_point(layout, page_idx, page_pt)
        {
            let _ = select_drawing_at_hit(session, &hit);
        } else {
            let _ = hit_test_and_select_at_page_point(session, page_idx, page_pt, false);
        }
    }

    let snap = build_context_menu_snapshot(session);
    let grammar_json = snap.grammar_issue.map(|g| {
        json!({
            "category": proof_category_str(g.category),
            "ruleCode": g.rule_code,
            "message": g.message,
            "paragraphId": g.paragraph_id,
            "utf16Start": g.utf16_start,
            "utf16End": g.utf16_end,
            "suggestions": g.suggestions,
        })
    });
    let compliance_json = snap.compliance_issue.map(|c| {
        json!({
            "ruleId": c.rule_id,
            "ruleTitle": c.rule_title,
            "language": c.language,
            "message": c.message,
            "sourceRef": c.source_ref,
            "currentText": c.current_text,
            "suggestions": c.suggestions,
        })
    });

    let val = json!({
        "spellingWord": snap.spelling_word,
        "suggestions": snap.suggestions,
        "grammarIssue": grammar_json,
        "complianceIssue": compliance_json,
        "synonymWord": snap.synonym_word,
        "synonyms": snap.synonyms,
        "inTable": snap.in_table,
        "hasSelection": snap.has_selection,
        "hasDrawing": snap.has_drawing,
        "hasHyperlink": snap.has_hyperlink,
        "hyperlinkId": snap.hyperlink_id.map(|id| id.0),
        "canUndo": snap.can_undo,
        "canRedo": snap.can_redo,
        "canAddComment": snap.can_add_comment,
        "activeRevisionGroupId": snap.active_revision_group_id,
        "canAcceptChange": snap.can_accept_change,
        "canRejectChange": snap.can_reject_change,
        "activeCommentId": snap.active_comment_id,
        "activeCommentIsCurrentUser": snap.active_comment_is_current_user,
        "canEditComment": snap.can_edit_comment,
        "canRemoveComment": snap.can_remove_comment,
    });
    Ok(serde_json::to_string(&val)?)
}

pub(crate) fn insert_image_bytes(
    session: &mut EditorSession,
    bytes: &[u8],
    filename: &str,
    alt_text: Option<&str>,
) -> Result<(), AndroidFfiError> {
    if bytes.is_empty() {
        return Err(AndroidFfiError::invalid_input(
            "image bytes must not be empty",
        ));
    }
    let content_type = infer_image_mime(filename, bytes);
    let name = sanitize_image_name(filename);
    let mut map = serde_json::Map::new();
    map.insert(
        "bytesBase64".to_owned(),
        Value::String(encode_base64(bytes)),
    );
    map.insert(
        "contentType".to_owned(),
        Value::String(content_type.to_owned()),
    );
    map.insert("name".to_owned(), Value::String(name));
    if let Some(alt) = alt_text.map(str::trim).filter(|s| !s.is_empty()) {
        map.insert("altText".to_owned(), Value::String(alt.to_owned()));
    }

    let cmd =
        CommandId::new("image.insert").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
    let _ = session.execute_command(CommandRequest::new(cmd, Value::Object(map)))?;
    Ok(())
}

fn validate_page_coords(x_pt: f64, y_pt: f64) -> Result<(), AndroidFfiError> {
    if !x_pt.is_finite() || !y_pt.is_finite() {
        return Err(AndroidFfiError::invalid_input(
            "page coordinates must be finite",
        ));
    }
    Ok(())
}

fn to_u32(val: usize) -> u32 {
    u32::try_from(val).unwrap_or(u32::MAX)
}

fn clipboard_payload_to_android(payload: ClipboardPayload) -> AndroidClipboardData {
    AndroidClipboardData {
        plain_text: payload.plain_text.unwrap_or_default(),
        html: payload.word_html,
        image_png: payload.png_bytes,
    }
}

fn parse_paste_mode(raw: &str) -> Result<PasteMode, AndroidFfiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "default" | "keep_source" | "keepsource" | "keepsourceformatting" => {
            Ok(PasteMode::KeepSourceFormatting)
        }
        "merge" | "merge_formatting" | "mergeformatting" => Ok(PasteMode::MergeFormatting),
        "plain_text" | "plaintext" | "keep_text_only" | "keeptextonly" => {
            Ok(PasteMode::KeepTextOnly)
        }
        other => Err(AndroidFfiError::invalid_input(format!(
            "unsupported paste mode `{other}`"
        ))),
    }
}

const fn proof_category_str(cat: ProofCategory) -> &'static str {
    match cat {
        ProofCategory::Spelling => "spelling",
        ProofCategory::Grammar => "grammar",
        ProofCategory::Style => "style",
        ProofCategory::Compliance => "compliance",
    }
}

fn parse_android_key_code(key_name: &str) -> Option<KeyCode> {
    let trimmed = key_name.trim();
    if trimmed == " " {
        return Some(KeyCode::Space);
    }
    let upper = trimmed.to_ascii_uppercase();
    let normalized = upper.strip_prefix("KEYCODE_").unwrap_or(&upper);
    if let Some(special) = match_named_key(normalized) {
        return Some(special);
    }
    if let Some(fkey) = match_function_key(normalized) {
        return Some(fkey);
    }
    let lower = normalized.to_ascii_lowercase();
    let mut chars = lower.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) if !ch.is_control() => Some(KeyCode::Char(ch)),
        _ => None,
    }
}

fn match_named_key(upper: &str) -> Option<KeyCode> {
    Some(match upper {
        "PLUS" | "NUMPAD_ADD" | "ADD" | "KP_ADD" | "+" => KeyCode::Char('+'),
        "MINUS" | "NUMPAD_SUBTRACT" | "SUBTRACT" | "KP_SUBTRACT" | "-" => KeyCode::Char('-'),
        "EQUALS" | "=" => KeyCode::Char('='),
        "COMMA" | "," => KeyCode::Char(','),
        "PAGE_UP" | "PAGEUP" => KeyCode::PageUp,
        "PAGE_DOWN" | "PAGEDOWN" => KeyCode::PageDown,
        "DPAD_LEFT" | "ARROW_LEFT" | "ARROWLEFT" | "LEFT" => KeyCode::ArrowLeft,
        "DPAD_RIGHT" | "ARROW_RIGHT" | "ARROWRIGHT" | "RIGHT" => KeyCode::ArrowRight,
        "DPAD_UP" | "ARROW_UP" | "ARROWUP" | "UP" => KeyCode::ArrowUp,
        "DPAD_DOWN" | "ARROW_DOWN" | "ARROWDOWN" | "DOWN" => KeyCode::ArrowDown,
        "MOVE_HOME" | "HOME" => KeyCode::Home,
        "MOVE_END" | "END" => KeyCode::End,
        "ENTER" | "NUMPAD_ENTER" | "RETURN" => KeyCode::Enter,
        "TAB" => KeyCode::Tab,
        "DEL" | "BACKSPACE" => KeyCode::Backspace,
        "FORWARD_DEL" | "DELETE" => KeyCode::Delete,
        "ESCAPE" | "ESC" => KeyCode::Escape,
        "SPACE" => KeyCode::Space,
        _ => return None,
    })
}

fn match_function_key(upper: &str) -> Option<KeyCode> {
    Some(match upper {
        "F1" => KeyCode::F1,
        "F2" => KeyCode::F2,
        "F3" => KeyCode::F3,
        "F4" => KeyCode::F4,
        "F5" => KeyCode::F5,
        "F6" => KeyCode::F6,
        "F7" => KeyCode::F7,
        "F8" => KeyCode::F8,
        "F9" => KeyCode::F9,
        "F10" => KeyCode::F10,
        "F11" => KeyCode::F11,
        "F12" => KeyCode::F12,
        _ => return None,
    })
}

fn infer_image_mime(filename: &str, bytes: &[u8]) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "jxl" => "image/jxl",
        "svg" => "image/svg+xml",
        _ => sniff_image_mime(bytes),
    }
}

fn sniff_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        "image/png"
    }
}

fn sanitize_image_name(filename: &str) -> String {
    let leaf = filename.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let stem = leaf.rsplit_once('.').map_or(leaf, |(s, _)| s);
    let clean: String = stem
        .chars()
        .filter(|&c| !c.is_control() && c != '<' && c != '>' && c != '&' && c != '"')
        .take(64)
        .collect();
    if clean.trim().is_empty() {
        "Picture".to_owned()
    } else {
        clean
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b2 & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests;
