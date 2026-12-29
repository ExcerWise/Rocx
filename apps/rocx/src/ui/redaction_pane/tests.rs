use super::{RedactionJumpTarget, apply_redaction_jump_selection, build_mark_summaries};
use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::{CommandId, RedactionTarget};
use rocx_i18n::{Locale, catalog};
use serde_json::json;

fn exec(session: &mut EditorSession, cmd: &str, params: serde_json::Value) {
    session
        .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
        .unwrap_or_else(|e| panic!("command `{cmd}` failed: {e}"));
}

#[test]
fn redaction_jump_selects_range_and_resolves_page2_scroll_targets() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Page 1 intro" }),
    );
    exec(&mut session, "edit.insertPageBreak", json!({}));
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Page two secret: 999-88-7777" }),
    );
    exec(&mut session, "edit.splitParagraph", json!({}));
    exec(
        &mut session,
        "style.create",
        json!({ "styleId": "Classified", "name": "Classified", "kind": "paragraph", "redact": true }),
    );
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Classified" }),
    );
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Auto redacted on page two" }),
    );
    exec(
        &mut session,
        "redact.findAndMark",
        json!({ "query": "999-88-7777" }),
    );
    exec(
        &mut session,
        "redact.addRect",
        json!({ "pageIndex": 1, "xPt": 72, "yPt": 200, "widthPt": 140, "heightPt": 24 }),
    );

    // Move caret back to Page 1 before jumping.
    exec(
        &mut session,
        "nav.goTo",
        json!({ "kind": "page", "value": 1 }),
    );
    let page1_pos = session.selection().anchor();

    let cat = catalog(Locale::En);
    let summaries = build_mark_summaries(session.package(), session.redaction_marks(), cat);
    assert_eq!(summaries.len(), 2);

    let text_target = summaries[0].jump.clone().expect("text mark jump target");
    let (expected_start, expected_end) = match &session.redaction_marks()[0].target {
        RedactionTarget::ParagraphRange {
            utf16_start,
            utf16_end,
            ..
        } => (*utf16_start, *utf16_end),
        other => panic!("expected ParagraphRange, got {other:?}"),
    };
    assert!(matches!(
        text_target,
        RedactionJumpTarget::ParagraphRange {
            utf16_start,
            utf16_end,
            ..
        } if utf16_start == expected_start && utf16_end == expected_end
    ));

    let rect_target = summaries[1].jump.clone().expect("page rect jump target");
    assert_eq!(
        rect_target,
        RedactionJumpTarget::PageRect {
            page_index: 1,
            y_pt: 200.0,
        }
    );

    // Jump to Page 2 text range: selection becomes the exact non-collapsed span on Page 2.
    let (page_idx, y_pt) =
        apply_redaction_jump_selection(&mut session, &text_target).expect("text scroll target");
    assert_eq!(page_idx, 1);
    assert!(y_pt > 0.0);
    let sel = session.selection();
    assert_ne!(sel.anchor(), page1_pos);
    assert_eq!(sel.anchor().utf16_offset, expected_start);
    assert_eq!(sel.focus().utf16_offset, expected_end);
    assert!(!sel.is_collapsed());

    // Jump back to Page 1, then jump to the automatic style-redacted paragraph on Page 2.
    exec(
        &mut session,
        "nav.goTo",
        json!({ "kind": "page", "value": 1 }),
    );
    let auto_paras = session.style_redacted_paragraphs();
    assert_eq!(auto_paras.len(), 1);
    let auto_target = RedactionJumpTarget::Paragraph {
        part_id: auto_paras[0].part_id.clone(),
        paragraph_id: auto_paras[0].paragraph_id,
    };
    let (auto_page, auto_y) =
        apply_redaction_jump_selection(&mut session, &auto_target).expect("auto scroll target");
    assert_eq!(auto_page, 1);
    assert!(auto_y > y_pt);
    assert_eq!(
        session.selection().anchor().paragraph_id,
        auto_paras[0].paragraph_id
    );

    // Jump to Page 2 rect returns exact page/y anchor.
    assert_eq!(
        apply_redaction_jump_selection(&mut session, &rect_target),
        Some((1, 200.0))
    );
}
