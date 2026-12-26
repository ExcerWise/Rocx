use rocx_app_core::ime::DocumentImeController;
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{
    AndroidClipboardData, context_menu_json, copy_selection_clipboard, cut_selection_clipboard,
    drag_selection_handle, handle_hardware_key, ime_delete_surrounding, ime_finish_composing,
    ime_replace_range, ime_set_composing_in_range, ime_set_selection, ime_text_for_range,
    insert_image_bytes, paste_clipboard, selection_state, tap_select,
};
use crate::error::AndroidFfiError;

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn blank_session() -> EditorSession {
    EditorSession::new_blank(SessionConfig::default()).expect("blank session")
}

#[test]
fn ime_composing_surrogates_hangul_and_delete_surrounding_work() {
    let mut s = blank_session();
    ime_replace_range(&mut s, 0, 0, "Hello 😀world").expect("insert emoji text");
    assert_eq!(
        ime_text_for_range(&s, 6, 8),
        "😀",
        "UTF-16 surrogate pair slices cleanly"
    );

    // Set Hangul composing preedit at the end and finish composing in-place.
    let end = DocumentImeController::text_length_utf16(&s).expect("len") as u32;
    ime_set_composing_in_range(&mut s, end, end, "한").expect("hangul compose 1");
    ime_set_composing_in_range(&mut s, end, end + 1, "한글").expect("hangul compose 2");
    let st = selection_state(&mut s).expect("selection state while composing");
    assert_eq!(st.composing_start, Some(end));
    assert_eq!(st.composing_end, Some(end + 2));

    ime_finish_composing(&mut s).expect("finish composing commits text");
    let st2 = selection_state(&mut s).expect("state after finish");
    assert_eq!(st2.composing_start, None);
    assert_eq!(st2.composing_end, None);
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("Hello 😀world한글")
    );

    // Place caret right after 😀 (offset 8) and delete surrounding (1 unit before -> snaps whole 😀, 5 after -> "world").
    ime_set_selection(&mut s, 8, 8).expect("caret after emoji");
    ime_delete_surrounding(&mut s, 1, 5).expect("delete surrounding");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("Hello 한글")
    );
    let st3 = selection_state(&mut s).expect("state after delete surrounding");
    assert_eq!(st3.utf16_start, 6);
    assert_eq!(st3.utf16_end, 6);

    // Finishing composing when inactive is a clean no-op; delete_surrounding(0, 0) is no-op.
    ime_finish_composing(&mut s).expect("noop finish");
    ime_delete_surrounding(&mut s, 0, 0).expect("noop delete");

    // Replace range with empty string deletes range.
    ime_replace_range(&mut s, 0, 6, "").expect("delete prefix");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("한글")
    );
}

#[test]
fn tap_select_handle_drag_and_context_menu_work() {
    let mut s = blank_session();
    ime_replace_range(&mut s, 0, 0, "Alpha Beta Gamma").expect("insert");
    let state_after = selection_state(&mut s).expect("state");
    assert!(!state_after.has_selection);

    // Double tap at caret position selects a word; triple tap selects whole paragraph.
    let word_sel = tap_select(
        &mut s,
        state_after.caret_page_index,
        state_after.caret_x_pt - 10.0,
        state_after.caret_top_pt + 4.0,
        2,
        false,
    )
    .expect("double tap word");
    assert!(word_sel.has_selection);
    assert!(!word_sel.selected_text.is_empty());

    let para_sel = tap_select(
        &mut s,
        state_after.caret_page_index,
        state_after.caret_x_pt - 10.0,
        state_after.caret_top_pt + 4.0,
        3,
        false,
    )
    .expect("triple tap para");
    assert_eq!(para_sel.selected_text, "Alpha Beta Gamma");
    assert!(!para_sel.selection_rects.is_empty());

    // Drag start handle inward.
    let dragged = drag_selection_handle(
        &mut s,
        true,
        state_after.caret_page_index,
        state_after.caret_x_pt - 15.0,
        state_after.caret_top_pt + 4.0,
    )
    .expect("drag start handle");
    assert!(dragged.utf16_end <= para_sel.utf16_end);

    // Single tap collapses caret; extend_selection=true extends.
    let single = tap_select(
        &mut s,
        state_after.caret_page_index,
        72.0,
        state_after.caret_top_pt + 4.0,
        1,
        false,
    )
    .expect("single tap");
    assert!(!single.has_selection);

    let _extended = tap_select(
        &mut s,
        state_after.caret_page_index,
        state_after.caret_x_pt,
        state_after.caret_top_pt + 4.0,
        1,
        true,
    )
    .expect("extend tap");

    // Context menu JSON returns valid snapshot.
    let menu_str = context_menu_json(
        &mut s,
        state_after.caret_page_index,
        72.0,
        state_after.caret_top_pt + 4.0,
    )
    .expect("context menu");
    let parsed: serde_json::Value = serde_json::from_str(&menu_str).expect("valid json");
    assert!(parsed.get("canUndo").is_some());
    assert!(parsed.get("hasSelection").is_some());

    // Invalid tap coordinates and tap_count=0 rejected.
    assert!(matches!(
        tap_select(&mut s, 0, f64::NAN, 10.0, 1, false),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
    assert!(matches!(
        tap_select(&mut s, 0, 10.0, 10.0, 0, false),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
}

#[test]
fn clipboard_hardware_shortcuts_and_image_insert_work() {
    let mut s = blank_session();
    ime_replace_range(&mut s, 0, 0, "CopyMe").expect("insert");
    ime_set_selection(&mut s, 0, 6).expect("select all");

    // Hardware shortcut Ctrl+B toggles bold.
    let bold_res =
        handle_hardware_key(&mut s, "KEYCODE_B", true, false, false, false).expect("ctrl+b");
    assert_eq!(bold_res.as_deref(), Some("text.bold"));

    // Hardware shortcut Ctrl+F returns ui trigger without failing.
    let find_res = handle_hardware_key(&mut s, "f", true, false, false, false).expect("ctrl+f");
    assert_eq!(find_res.as_deref(), Some("ui.openFind"));

    // Unknown key returns None.
    assert_eq!(
        handle_hardware_key(&mut s, "VOLUME_UP", false, false, false, false).expect("unknown"),
        None
    );

    // Copy, cut, paste modes.
    let copied = copy_selection_clipboard(&mut s).expect("copy");
    assert_eq!(copied.plain_text, "CopyMe");
    assert!(copied.html.is_some());

    let cut = cut_selection_clipboard(&mut s).expect("cut");
    assert_eq!(cut.plain_text, "CopyMe");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("")
    );

    paste_clipboard(&mut s, copied.clone(), "plain_text").expect("paste plain");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("CopyMe")
    );

    paste_clipboard(
        &mut s,
        AndroidClipboardData {
            plain_text: " More".to_owned(),
            html: None,
            image_png: None,
        },
        "merge",
    )
    .expect("paste merge");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("CopyMe More")
    );

    assert!(matches!(
        paste_clipboard(&mut s, copied, "bogus"),
        Err(AndroidFfiError::InvalidInput { .. })
    ));

    // Insert image bytes + tap-select drawing.
    insert_image_bytes(&mut s, TINY_PNG, "photo.png", Some("Sample alt")).expect("insert png");
    assert!(s.selection().selected_drawing().is_some());

    // Empty image bytes rejected.
    assert!(matches!(
        insert_image_bytes(&mut s, &[], "empty.png", None),
        Err(AndroidFfiError::InvalidInput { .. })
    ));

    // Escape cancels active IME composition.
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": " " }),
    ))
    .expect("space");
    let len = DocumentImeController::text_length_utf16(&s).expect("len") as u32;
    ime_set_composing_in_range(&mut s, len, len, "abc").expect("compose");
    let esc = handle_hardware_key(&mut s, "ESCAPE", false, false, false, false).expect("esc");
    assert_eq!(esc.as_deref(), Some("ime.cancel"));
    assert!(!s.ime().is_active());
}

#[test]
fn keycodes_image_mimes_png_paste_and_reversed_selection_branches_work() {
    let mut s = blank_session();
    // Ctrl+Z on empty undo stack returns Ok(None) cleanly.
    assert_eq!(
        handle_hardware_key(&mut s, "z", true, false, false, false).expect("disabled undo"),
        None
    );

    ime_replace_range(&mut s, 0, 0, "One Two").expect("insert");
    // Navigation keys & macOS Meta shortcut fallback.
    assert_eq!(
        handle_hardware_key(&mut s, "KEYCODE_DPAD_LEFT", false, false, false, false)
            .expect("left")
            .as_deref(),
        Some("edit.moveCaret")
    );
    assert_eq!(
        handle_hardware_key(&mut s, "KEYCODE_MOVE_HOME", false, false, false, false)
            .expect("home")
            .as_deref(),
        Some("edit.moveCaret")
    );
    assert_eq!(
        handle_hardware_key(&mut s, "KEYCODE_MOVE_END", false, true, false, false)
            .expect("shift+end")
            .as_deref(),
        Some("edit.moveCaret")
    );
    assert_eq!(
        handle_hardware_key(&mut s, "a", false, false, false, true)
            .expect("meta+a")
            .as_deref(),
        Some("edit.selectAll")
    );
    assert_eq!(
        handle_hardware_key(&mut s, "KEYCODE_DEL", false, true, false, false)
            .expect("shift+backspace")
            .as_deref(),
        Some("edit.deleteBackward")
    );

    // Reversed selection + delete_surrounding while composing.
    ime_replace_range(&mut s, 0, 0, "Alpha Beta").expect("insert");
    ime_set_selection(&mut s, 5, 2).expect("reversed selection");
    ime_delete_surrounding(&mut s, 1, 1).expect("delete around reversed");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("AphaBeta")
    );

    let end = DocumentImeController::text_length_utf16(&s).expect("len") as u32;
    ime_set_composing_in_range(&mut s, end, end, "Z").expect("compose");
    ime_delete_surrounding(&mut s, 1, 0).expect("delete surrounding commits composing");
    assert!(!s.ime().is_active());

    // PNG clipboard paste + image sniffing without extension.
    paste_clipboard(
        &mut s,
        AndroidClipboardData {
            plain_text: String::new(),
            html: None,
            image_png: Some(TINY_PNG.to_vec()),
        },
        "default",
    )
    .expect("paste png");
    insert_image_bytes(&mut s, TINY_PNG, "noext", None).expect("sniff png");
    assert!(s.selection().selected_drawing().is_some());

    // Tap-select on selected drawing page location and context menu.
    let st = selection_state(&mut s).expect("state");
    let tapped =
        tap_select(&mut s, 0, st.caret_x_pt, st.caret_top_pt + 2.0, 1, false).expect("tap");
    let _ = context_menu_json(
        &mut s,
        tapped.caret_page_index,
        tapped.caret_x_pt,
        tapped.caret_top_pt,
    )
    .expect("ctx");
}

#[test]
fn ime_delete_surrounding_stays_in_sync_across_multibyte_grapheme_clusters() {
    let mut s = blank_session();
    // "a" (1) + "😀" (2 UTF-16) + "b" (1) = 4 UTF-16 code units.
    ime_replace_range(&mut s, 0, 0, "a\u{1F600}b").expect("insert emoji");
    // Place caret between "a" and "😀" (offset 1), delete 1 before and 1 after (snaps over full emoji).
    ime_set_selection(&mut s, 1, 1).expect("caret before emoji");
    ime_delete_surrounding(&mut s, 1, 1).expect("delete around emoji");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("b")
    );
    let sel = DocumentImeController::selected_text_range(&s).expect("selection");
    assert_eq!(sel.range, 0..0);

    // Also test combining sequence: "x" + "e\u{0301}" (2 UTF-16 grapheme) + "y".
    ime_replace_range(&mut s, 0, 1, "xe\u{0301}y").expect("insert combining");
    ime_set_selection(&mut s, 1, 1).expect("caret before combining");
    ime_delete_surrounding(&mut s, 1, 1).expect("delete around combining cluster");
    assert_eq!(
        DocumentImeController::active_paragraph_text(&s).as_deref(),
        Some("y")
    );
}
