#![forbid(unsafe_code)]

//! Platform-agnostic UTF-16 <-> [`EditorSession`] IME controller.

use std::ops::Range;

use rocx_commands::{CommandError, CommandRequest, DocumentSelection, EditorSession};
use rocx_contracts::CommandId;
use rocx_layout::CaretPosition;
use rocx_store::ops::find_element_in_part;
use serde_json::json;

/// Platform-agnostic UTF-16 selection span inside the active paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf16SelectionRange {
    /// UTF-16 code-unit range relative to the active paragraph's projected text.
    pub range: Range<usize>,
    /// `true` when the selection anchor follows the focus (backward selection).
    pub reversed: bool,
}

/// Stateless UTF-16 <-> `EditorSession` IME controller shared by desktop and tablet hosts.
pub struct DocumentImeController;

impl DocumentImeController {
    /// Returns the active paragraph's projected plain text in the current `StoryScope` and markup mode.
    #[must_use]
    pub fn active_paragraph_text(session: &EditorSession) -> Option<String> {
        let focus = session.selection().focus();
        let part = session.package().part(&focus.part_id)?;
        let para = find_element_in_part(part, focus.paragraph_id)?;
        Some(session.project_paragraph_text(para))
    }

    /// Returns total UTF-16 code units of the active paragraph.
    #[must_use]
    pub fn text_length_utf16(session: &EditorSession) -> Option<usize> {
        Some(Self::active_paragraph_text(session)?.encode_utf16().count())
    }

    /// Slices `range_utf16` from the active paragraph and writes the clamped `adjusted_range`.
    #[must_use]
    pub fn text_for_range(
        session: &EditorSession,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
    ) -> Option<String> {
        let text = Self::active_paragraph_text(session)?;
        let lo = range_utf16.start.min(range_utf16.end);
        let hi = range_utf16.start.max(range_utf16.end);
        let (start_byte, start_u16) = utf16_offset_to_byte_and_snapped(&text, lo);
        let (end_byte, end_u16) = utf16_offset_to_byte_and_snapped(&text, hi);
        *adjusted_range = Some(start_u16..end_u16);
        Some(text[start_byte..end_byte].to_owned())
    }

    /// Returns the active selection's UTF-16 range within the focus paragraph.
    #[must_use]
    pub fn selected_text_range(session: &EditorSession) -> Option<Utf16SelectionRange> {
        let sel = session.selection();
        let anchor = sel.anchor();
        let focus = sel.focus();
        if anchor.part_id == focus.part_id && anchor.paragraph_id == focus.paragraph_id {
            let start = anchor.utf16_offset.min(focus.utf16_offset) as usize;
            let end = anchor.utf16_offset.max(focus.utf16_offset) as usize;
            return Some(Utf16SelectionRange {
                range: start..end,
                reversed: anchor.utf16_offset > focus.utf16_offset,
            });
        }
        let off = focus.utf16_offset as usize;
        Some(Utf16SelectionRange {
            range: off..off,
            reversed: false,
        })
    }

    /// Updates selection within the focus paragraph by UTF-16 range, canceling stale preedit.
    pub fn set_selected_text_range(session: &mut EditorSession, range_utf16: Range<usize>) -> bool {
        apply_paragraph_utf16_range(session, range_utf16).is_ok()
    }

    /// Returns the currently marked (composing) UTF-16 range inside the paragraph.
    #[must_use]
    pub fn marked_text_range(session: &EditorSession) -> Option<Range<usize>> {
        session.ime().active().map(|active| {
            let start = active.start_utf16 as usize;
            let end = active.start_utf16.saturating_add(active.preedit_utf16_len) as usize;
            start..end
        })
    }

    /// Starts or updates an active IME composition preedit span.
    pub fn replace_and_mark_text_in_range(
        session: &mut EditorSession,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
    ) -> Result<bool, CommandError> {
        if let Some(range) = range_utf16 {
            let matches_marked = Self::marked_text_range(session).is_some_and(|m| m == range);
            if !matches_marked {
                if session.ime().is_active() {
                    exec_ime_command(session, "ime.commit", json!({}))?;
                }
                apply_paragraph_utf16_range(session, range)?;
            }
        }
        if !session.ime().is_active() {
            exec_ime_command(session, "ime.start", json!({}))?;
        }

        let new_len_u16 = u32::try_from(new_text.encode_utf16().count()).unwrap_or(u32::MAX);
        let cursor_u16 = new_selected_range
            .map_or(new_len_u16, |r| u32::try_from(r.end).unwrap_or(new_len_u16))
            .min(new_len_u16);
        exec_ime_command(
            session,
            "ime.update",
            json!({ "text": new_text, "cursorUtf16": cursor_u16 }),
        )?;
        Ok(true)
    }

    /// Commits IME composition or replaces `range_utf16` with plain `text`.
    pub fn replace_text_in_range(
        session: &mut EditorSession,
        range_utf16: Option<Range<usize>>,
        text: &str,
    ) -> Result<bool, CommandError> {
        if let Some(marked) = Self::marked_text_range(session)
            && range_utf16.as_ref().is_none_or(|range| *range == marked)
        {
            exec_ime_command(session, "ime.commit", json!({ "text": text }))?;
            return Ok(true);
        }

        if let Some(range) = range_utf16 {
            apply_paragraph_utf16_range(session, range)?;
        }
        if text.is_empty() {
            if !session.selection().is_collapsed() {
                let _ = session.execute_command(CommandRequest::new(
                    CommandId::new("edit.deleteBackward")?,
                    json!({ "unit": "char" }),
                ))?;
                return Ok(true);
            }
            return Ok(false);
        }

        insert_multiline_text(session, text)?;
        Ok(true)
    }

    /// Cancels/unmarks active preedit cleanly when aborted before commit.
    pub fn unmark_text(session: &mut EditorSession) -> Result<bool, CommandError> {
        if !session.ime().is_active() {
            return Ok(false);
        }
        exec_ime_command(session, "ime.cancel", json!({}))?;
        Ok(true)
    }

    /// Snaps `range_utf16.end` to a grapheme boundary inside the active paragraph and returns its [`CaretPosition`].
    #[must_use]
    pub fn caret_position_for_range_end(
        session: &EditorSession,
        range_utf16: Range<usize>,
    ) -> Option<CaretPosition> {
        let focus = session.selection().focus();
        let para_text = Self::active_paragraph_text(session)?;
        let offset = u32::try_from(range_utf16.end).unwrap_or(u32::MAX);
        let snapped = DocumentSelection::snap_to_grapheme(&para_text, offset, false);
        Some(CaretPosition {
            part_id: focus.part_id,
            paragraph_id: focus.paragraph_id,
            utf16_offset: snapped,
        })
    }
}

fn exec_ime_command(
    session: &mut EditorSession,
    cmd: &'static str,
    params: serde_json::Value,
) -> Result<(), CommandError> {
    let _ = session.execute_command(CommandRequest::new(CommandId::new(cmd)?, params))?;
    Ok(())
}

fn insert_multiline_text(session: &mut EditorSession, text: &str) -> Result<(), CommandError> {
    if !text.contains('\n') && !text.contains('\r') {
        let _ = session.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText")?,
            json!({ "text": text }),
        ))?;
        return Ok(());
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut parts = normalized.split('\n').peekable();
    while let Some(line) = parts.next() {
        if !line.is_empty() {
            let _ = session.execute_command(CommandRequest::new(
                CommandId::new("edit.insertText")?,
                json!({ "text": line }),
            ))?;
        }
        if parts.peek().is_some() {
            let _ = session.execute_command(CommandRequest::new(
                CommandId::new("edit.splitParagraph")?,
                json!({}),
            ))?;
        }
    }
    Ok(())
}

fn apply_paragraph_utf16_range(
    session: &mut EditorSession,
    range_utf16: Range<usize>,
) -> Result<(), CommandError> {
    let marked = DocumentImeController::marked_text_range(session);
    if marked.is_some() {
        exec_ime_command(session, "ime.cancel", json!({}))?;
    }
    let restored = session.ordered_selection();
    let position = |offset: usize| {
        let mut caret = session.selection().focus();
        if let Some(span) = &marked {
            // Cancellation can restore a range spanning multiple paragraphs.
            // Inside preedit, collapse to the start. The suffix belongs to the end.
            if offset >= span.end {
                caret = restored.end.clone();
                caret.utf16_offset = caret
                    .utf16_offset
                    .saturating_add(u32::try_from(offset - span.end).unwrap_or(u32::MAX));
                return caret;
            }
            if offset >= span.start {
                return restored.start.clone();
            }
            caret = restored.start.clone();
        }
        caret.utf16_offset = u32::try_from(offset).unwrap_or(u32::MAX);
        caret
    };
    let sel = DocumentSelection::new(
        session.selection().story().clone(),
        position(range_utf16.start),
        position(range_utf16.end),
    )?;
    session.set_selection(sel)
}

fn utf16_offset_to_byte_and_snapped(text: &str, target_utf16: usize) -> (usize, usize) {
    let mut u16_acc = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if u16_acc >= target_utf16 {
            return (byte_idx, u16_acc);
        }
        let next = u16_acc + ch.len_utf16();
        if target_utf16 < next {
            return (byte_idx, u16_acc);
        }
        u16_acc = next;
    }
    (text.len(), u16_acc)
}

#[cfg(test)]
mod tests;
