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
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::json;

    use super::{DocumentImeController, Utf16SelectionRange};

    #[test]
    fn ime_bridge_updates_commits_and_cancels_preedit_cleanly_with_selection_restore() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!session.snapshot().dirty);

        // Cancel on clean doc must keep dirty == false and restore selection cleanly.
        DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "に", Some(1..1))
            .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(0..1)
        );
        DocumentImeController::unmark_text(&mut session).unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert!(!session.snapshot().dirty);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("")
        );

        // Full composition update -> commit -> undo cycle.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Hello " }),
            ))
            .unwrap();

        DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "に", Some(1..1))
            .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(6..7),
            "にほん",
            Some(3..3),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(6..9)
        );
        let mut adjusted = None;
        assert_eq!(
            DocumentImeController::text_for_range(&session, 6..9, &mut adjusted).as_deref(),
            Some("にほん")
        );
        assert_eq!(adjusted, Some(6..9));
        assert_eq!(
            DocumentImeController::selected_text_range(&session),
            Some(Utf16SelectionRange {
                range: 9..9,
                reversed: false,
            })
        );
        assert_eq!(DocumentImeController::text_length_utf16(&session), Some(9));

        DocumentImeController::replace_text_in_range(&mut session, Some(6..9), "日本").unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("Hello 日本")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("Hello ")
        );
    }

    fn build_ime_test_session(body_inner: &str, settings_inner: &str) -> EditorSession {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS,
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT,
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS,
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
            rocx_store::WML_NS,
        );
        let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
        let settings = format!(
            r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
            rocx_store::WML_NS,
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) =
            rocx_store::OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    #[test]
    fn ime_bridge_enforces_tracked_changes_and_locked_sdt_guards() {
        for settings in [
            "<w:trackRevisions/>",
            r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        ] {
            let mut tracked =
                build_ime_test_session("<w:p><w:r><w:t>Hi</w:t></w:r></w:p>", settings);
            assert!(DocumentImeController::set_selected_text_range(
                &mut tracked,
                2..2
            ));
            DocumentImeController::replace_and_mark_text_in_range(
                &mut tracked,
                None,
                "に",
                Some(1..1),
            )
            .unwrap();
            assert!(tracked.ime().is_active());
            assert_eq!(
                DocumentImeController::active_paragraph_text(&tracked).as_deref(),
                Some("Hiに")
            );
            DocumentImeController::replace_text_in_range(&mut tracked, None, "日").unwrap();
            assert!(!tracked.ime().is_active());
            assert_eq!(
                DocumentImeController::active_paragraph_text(&tracked).as_deref(),
                Some("Hi日")
            );
            let p0 = tracked.store().body().index().paragraphs()[0];
            let para_tracked =
                rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
            assert!(para_tracked.children.iter().any(|c| {
                c.as_element()
                    .is_some_and(|e| e.kind == rocx_store::NodeKind::RevisionInsert)
            }));
            tracked
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.undo").unwrap(),
                    json!({}),
                ))
                .unwrap();
            let para_undone =
                rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
            assert_eq!(rocx_store::project_final_paragraph_text(para_undone), "Hi");
        }

        for blocked_edit in ["readOnly", "comments", "forms"] {
            let mut protected = build_ime_test_session(
                "<w:p><w:r><w:t>Protected</w:t></w:r></w:p>",
                &format!(r#"<w:documentProtection w:edit="{blocked_edit}" w:enforcement="1"/>"#),
            );
            assert!(
                DocumentImeController::replace_and_mark_text_in_range(
                    &mut protected,
                    None,
                    "に",
                    Some(1..1),
                )
                .is_err(),
                "{blocked_edit} must refuse IME start"
            );
            assert!(!protected.ime().is_active());
            assert_eq!(
                DocumentImeController::active_paragraph_text(&protected).as_deref(),
                Some("Protected")
            );
        }

        let mut locked = build_ime_test_session(
            r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
            "",
        );
        assert!(
            DocumentImeController::replace_and_mark_text_in_range(
                &mut locked,
                None,
                "に",
                Some(1..1),
            )
            .is_err()
        );
        assert!(!locked.ime().is_active());
        assert_eq!(
            DocumentImeController::active_paragraph_text(&locked).as_deref(),
            Some("Locked")
        );
    }

    #[test]
    fn ime_bridge_aligns_offsets_in_all_markup_and_original_modes_under_track_changes() {
        let body = r#"<w:p><w:del w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:r><w:t>Hello</w:t></w:r></w:p>"#;
        let mut all_markup = build_ime_test_session(body, "<w:trackRevisions/>");
        all_markup.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&all_markup).as_deref(),
            Some("old Hello")
        );
        assert!(DocumentImeController::set_selected_text_range(
            &mut all_markup,
            9..9
        ));
        DocumentImeController::replace_and_mark_text_in_range(
            &mut all_markup,
            None,
            "´",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&all_markup),
            Some(9..10)
        );
        let mut adjusted = None;
        assert_eq!(
            DocumentImeController::text_for_range(&all_markup, 9..10, &mut adjusted).as_deref(),
            Some("´")
        );
        DocumentImeController::replace_text_in_range(&mut all_markup, Some(9..10), "é").unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&all_markup).as_deref(),
            Some("old Helloé")
        );
        let p0 = all_markup.store().body().index().paragraphs()[0];
        let para_all =
            rocx_store::ops::find_element_in_part(all_markup.package().main_part(), p0).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(para_all), "Helloé");

        let mut original = build_ime_test_session(body, "<w:trackRevisions/>");
        original.set_markup_mode(rocx_contracts::MarkupViewMode::Original);
        assert!(DocumentImeController::set_selected_text_range(
            &mut original,
            9..9
        ));
        DocumentImeController::replace_and_mark_text_in_range(
            &mut original,
            None,
            "に",
            Some(1..1),
        )
        .unwrap();
        DocumentImeController::replace_text_in_range(&mut original, None, "日本").unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&original).as_deref(),
            Some("old Hello")
        );
        let p0_orig = original.store().body().index().paragraphs()[0];
        let para_orig =
            rocx_store::ops::find_element_in_part(original.package().main_part(), p0_orig).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(para_orig),
            "Hello日本"
        );
    }

    #[test]
    fn ime_bridge_non_marked_replace_after_preedit_remaps_utf16_offsets_cleanly() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "ab cd" }),
            ))
            .unwrap();
        assert!(DocumentImeController::set_selected_text_range(
            &mut session,
            2..2
        ));
        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            None,
            "XYZ",
            Some(3..3),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("abXYZ cd")
        );
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(2..5)
        );

        // Replace `"cd"` at active UTF-16 range 6..8 (after the 3-unit preedit at 2..5).
        DocumentImeController::replace_text_in_range(&mut session, Some(6..8), "EF").unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("ab EF")
        );
    }

    #[test]
    fn ime_cancel_maps_suffix_to_restored_second_paragraph() {
        let mut s = build_ime_test_session(
            "<w:p><w:r><w:t>abX</w:t></w:r></w:p><w:p><w:r><w:t>Ycd</w:t></w:r></w:p>",
            "",
        );
        let paragraphs = s.store().body().index().paragraphs();
        let mut start = s.selection().focus();
        start.paragraph_id = paragraphs[0];
        start.utf16_offset = 2;
        let mut end = start.clone();
        end.paragraph_id = paragraphs[1];
        end.utf16_offset = 1;
        s.set_selection(
            super::DocumentSelection::new(s.selection().story().clone(), end.clone(), start)
                .unwrap(),
        )
        .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(&mut s, None, "Z", None).unwrap();
        assert_eq!(
            DocumentImeController::active_paragraph_text(&s).unwrap(),
            "abZcd"
        );
        assert!(DocumentImeController::set_selected_text_range(&mut s, 3..5));
        assert_eq!(s.selection().anchor(), end);
        assert_eq!(s.selection().focus().utf16_offset, 3);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&s).unwrap(),
            "Ycd"
        );
        assert!(!s.lifecycle().dirty);
    }

    #[test]
    fn ime_cancel_preserves_projected_suffix_with_tracking() {
        let mut s = build_ime_test_session(
            "<w:p><w:r><w:t>abXXcd</w:t></w:r></w:p>",
            "<w:trackRevisions/>",
        );
        s.set_markup_mode(rocx_contracts::MarkupViewMode::AllMarkup);
        DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "Z", None)
            .unwrap();
        let suffix = DocumentImeController::active_paragraph_text(&s)
            .unwrap()
            .find("cd")
            .unwrap();
        assert!(DocumentImeController::set_selected_text_range(
            &mut s,
            suffix..suffix + 2
        ));
        assert_eq!(
            DocumentImeController::selected_text_range(&s)
                .unwrap()
                .range,
            4..6
        );
        assert!(!s.lifecycle().dirty);
    }

    #[test]
    fn ime_cancel_keeps_prefix_and_collapses_interior_to_restored_start() {
        for (requested, expected) in [(0..1, 0..1), (2..4, 2..2), (1..5, 1..4)] {
            let mut s = build_ime_test_session("<w:p><w:r><w:t>abXXcd</w:t></w:r></w:p>", "");
            DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "XYZ", None)
                .unwrap();
            assert!(DocumentImeController::set_selected_text_range(
                &mut s, requested
            ));
            assert_eq!(
                DocumentImeController::selected_text_range(&s)
                    .unwrap()
                    .range,
                expected
            );
            assert!(!s.lifecycle().dirty);
        }
    }

    #[test]
    fn ime_cancel_maps_suffix_past_restored_selection() {
        for original in ["XX", "😀", "a\u{301}"] {
            let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
            let text = format!("ab{original}cd");
            DocumentImeController::replace_text_in_range(&mut s, None, &text).unwrap();
            DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "한", None)
                .unwrap();
            assert!(DocumentImeController::set_selected_text_range(
                &mut s,
                std::ops::Range { start: 5, end: 3 }
            ));
            assert_eq!(
                DocumentImeController::selected_text_range(&s).unwrap(),
                Utf16SelectionRange {
                    range: 4..6,
                    reversed: true
                }
            );
            DocumentImeController::replace_and_mark_text_in_range(&mut s, Some(2..4), "한", None)
                .unwrap();
            DocumentImeController::replace_text_in_range(&mut s, Some(3..5), "EF").unwrap();
            assert_eq!(
                DocumentImeController::active_paragraph_text(&s).unwrap(),
                format!("ab{original}EF")
            );
            s.execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
            assert_eq!(
                DocumentImeController::active_paragraph_text(&s).unwrap(),
                text
            );
        }
    }

    #[test]
    fn hangul_ime_composes_syllables_in_place_and_commits_cleanly() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        // First syllable: ㅎ -> 하 -> 한, then commit "한".
        DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㅎ", Some(1..1))
            .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(0..1)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("ㅎ")
        );

        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(0..1),
            "하",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(0..1)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("하")
        );

        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(0..1),
            "한",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(0..1)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한")
        );

        DocumentImeController::replace_text_in_range(&mut session, Some(0..1), "한").unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한")
        );

        // Immediately compose next syllable: ㄱ -> 그 -> 글, then commit "글".
        DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㄱ", Some(1..1))
            .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(1..2)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한ㄱ")
        );

        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(1..2),
            "그",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(1..2)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한그")
        );

        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(1..2),
            "글",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(1..2)
        );
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한글")
        );

        DocumentImeController::replace_text_in_range(&mut session, Some(1..2), "글").unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("한글")
        );
    }

    #[test]
    fn hangul_ime_cancel_on_clean_document_restores_clean_state() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!session.snapshot().dirty);

        DocumentImeController::replace_and_mark_text_in_range(&mut session, None, "ㅎ", Some(1..1))
            .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut session,
            Some(0..1),
            "하",
            Some(1..1),
        )
        .unwrap();
        assert_eq!(
            DocumentImeController::marked_text_range(&session),
            Some(0..1)
        );

        DocumentImeController::unmark_text(&mut session).unwrap();
        assert_eq!(DocumentImeController::marked_text_range(&session), None);
        assert!(!session.snapshot().dirty);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&session).as_deref(),
            Some("")
        );
    }

    #[test]
    fn hangul_ime_track_changes_wraps_commit_in_ins_and_undo_reverts_cleanly() {
        let mut tracked = build_ime_test_session(
            r#"<w:p><w:r><w:t xml:space="preserve">Hi </w:t></w:r></w:p>"#,
            "<w:trackRevisions/>",
        );
        assert!(DocumentImeController::set_selected_text_range(
            &mut tracked,
            3..3
        ));

        DocumentImeController::replace_and_mark_text_in_range(&mut tracked, None, "ㅎ", Some(1..1))
            .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut tracked,
            Some(3..4),
            "하",
            Some(1..1),
        )
        .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut tracked,
            Some(3..4),
            "한",
            Some(1..1),
        )
        .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut tracked,
            Some(3..4),
            "한ㄱ",
            Some(2..2),
        )
        .unwrap();
        DocumentImeController::replace_and_mark_text_in_range(
            &mut tracked,
            Some(3..5),
            "한글",
            Some(2..2),
        )
        .unwrap();
        assert!(tracked.ime().is_active());

        DocumentImeController::replace_text_in_range(&mut tracked, Some(3..5), "한글").unwrap();
        assert!(!tracked.ime().is_active());
        assert_eq!(DocumentImeController::marked_text_range(&tracked), None);
        assert_eq!(
            DocumentImeController::active_paragraph_text(&tracked).as_deref(),
            Some("Hi 한글")
        );

        let p0 = tracked.store().body().index().paragraphs()[0];
        let para_tracked =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        let ins_el = para_tracked
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::RevisionInsert)
            .expect("expected <w:ins> wrapping Hangul commit");
        assert_eq!(rocx_store::project_final_paragraph_text(ins_el), "한글");

        tracked
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let para_undone =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(para_undone), "Hi ");
        assert_eq!(
            DocumentImeController::active_paragraph_text(&tracked).as_deref(),
            Some("Hi ")
        );
    }
}
