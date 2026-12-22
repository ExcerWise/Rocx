use rocx_contracts::NodeId;
use rocx_store::{NodeKind, OoxmlElement, OoxmlNode, StoreRejection, StoryScope};
use serde_json::json;

use super::{blank_session, exec, para_texts};
use crate::error::CommandError;
use crate::session::EditorSession;

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

fn insert_image(session: &mut EditorSession, floating: bool) -> NodeId {
    let mut params = json!({
        "bytesBase64": TINY_PNG_B64,
        "contentType": "image/png",
        "widthEmu": 914_400,
        "heightEmu": 914_400,
    });
    if floating {
        params["anchor"] = json!({
            "mode": "square",
            "relativeFromH": "page",
            "offsetXEmu": 914_400,
            "relativeFromV": "page",
            "offsetYEmu": 914_400,
        });
    }
    let res = exec(session, "image.insert", params).expect("image.insert");
    NodeId(res.data["drawingId"].as_u64().expect("drawingId"))
}

fn count_drawings_in_elem(el: &OoxmlElement) -> usize {
    let self_hit = usize::from(el.kind == NodeKind::Drawing);
    self_hit
        + el.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| count_drawings_in_elem(c))
            .sum::<usize>()
}

fn count_drawings_in_story(session: &EditorSession, story: &StoryScope) -> usize {
    crate::commands::story_part(session.package(), story)
        .map_or(0, |part| count_drawings_in_elem(&part.root))
}

#[test]
fn delete_forward_removes_inline_image_with_undo_redo() {
    let mut s = blank_session();
    let did = insert_image(&mut s, false);
    assert_eq!(s.selection().selected_drawing(), Some(did));
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);

    // Delete with unit=char right after image.insert (caret at offset 1 clamps to 0).
    let out = exec(&mut s, "edit.deleteForward", json!({ "unit": "char" }))
        .expect("deleteForward removes inline image");
    assert!(out.changed);
    assert_eq!(s.selection().selected_drawing(), None);
    assert_eq!(s.selection().focus().utf16_offset, 0);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 0);

    // Undo restores drawing; Delete with unit=word removes it again; Redo works cleanly.
    exec(&mut s, "edit.undo", json!({})).expect("undo");
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
    let mut sel = s.selection().clone();
    sel.set_selected_drawing(Some(did));
    s.set_selection(sel).expect("reselect drawing");
    let out_word = exec(&mut s, "edit.deleteForward", json!({ "unit": "word" }))
        .expect("deleteForward word removes inline image");
    assert!(out_word.changed);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 0);
    exec(&mut s, "edit.undo", json!({})).expect("undo word delete");
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
    exec(&mut s, "edit.redo", json!({})).expect("redo word delete");
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 0);
}

#[test]
fn delete_backward_removes_floating_image_and_supports_undo() {
    let mut s = blank_session();
    let did = insert_image(&mut s, true);
    assert_eq!(s.selection().selected_drawing(), Some(did));
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);

    let out = exec(&mut s, "edit.deleteBackward", json!({ "unit": "char" }))
        .expect("deleteBackward removes floating image");
    assert!(out.changed);
    assert_eq!(s.selection().selected_drawing(), None);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 0);

    exec(&mut s, "edit.undo", json!({})).expect("undo");
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
}

#[test]
fn delete_forward_removes_drawing_in_header_story() {
    let mut s = blank_session();
    let body_did = insert_image(&mut s, false);
    assert!(body_did.0 > 0);
    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "header", "type": "default" }),
    )
    .expect("create header");
    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "goToHeader" }),
    )
    .expect("enter header");
    let hdr_story = s.selection().story().clone();
    assert!(matches!(hdr_story, StoryScope::HeaderFooter { .. }));
    let hdr_did = insert_image(&mut s, false);
    assert_eq!(s.selection().selected_drawing(), Some(hdr_did));
    assert_eq!(count_drawings_in_story(&s, &hdr_story), 1);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);

    let out = exec(&mut s, "edit.deleteForward", json!({ "unit": "char" }))
        .expect("deleteForward in header");
    assert!(out.changed);
    assert_eq!(s.selection().selected_drawing(), None);
    assert_eq!(count_drawings_in_story(&s, &hdr_story), 0);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
}

#[test]
fn delete_selected_drawing_respects_tracked_changes_and_protection() {
    let mut s = blank_session();
    let did = insert_image(&mut s, false);
    exec(&mut s, "review.toggleTrackChanges", json!({})).expect("enable track changes");

    for cmd_name in ["edit.deleteForward", "edit.deleteBackward"] {
        let err = exec(&mut s, cmd_name, json!({ "unit": "char" })).unwrap_err();
        assert!(
            matches!(
                err,
                CommandError::Rejected(StoreRejection::TrackedChangesUnsupported)
            ),
            "expected TrackedChangesUnsupported, got {err:?}"
        );
        assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
        assert_eq!(s.selection().selected_drawing(), Some(did));
    }

    exec(&mut s, "review.toggleTrackChanges", json!({})).expect("disable track changes");

    exec(
        &mut s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforcement": true }),
    )
    .expect("enable readOnly protection");
    let ro_err = exec(&mut s, "edit.deleteForward", json!({ "unit": "char" })).unwrap_err();
    assert!(
        matches!(
            ro_err,
            CommandError::Rejected(StoreRejection::DocumentProtected)
        ),
        "expected DocumentProtected, got {ro_err:?}"
    );
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);

    exec(
        &mut s,
        "review.setDocumentProtection",
        json!({ "edit": "forms", "enforcement": true }),
    )
    .expect("enable forms protection");
    let forms_err = exec(&mut s, "edit.deleteForward", json!({ "unit": "char" })).unwrap_err();
    assert!(
        matches!(
            forms_err,
            CommandError::Rejected(StoreRejection::DocumentProtected)
        ),
        "expected DocumentProtected, got {forms_err:?}"
    );
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);
}

#[test]
fn delete_forward_removes_shape_drawing_and_preserves_text() {
    let mut s = blank_session();
    exec(&mut s, "edit.insertText", json!({ "text": "Keep" })).expect("insert text");
    let res = exec(
        &mut s,
        "insert.shape",
        json!({ "preset": "rect", "widthEmu": 914_400, "heightEmu": 457_200 }),
    )
    .expect("insert shape");
    let did = NodeId(res.data["drawingId"].as_u64().expect("shape drawingId"));
    let mut sel = s.selection().clone();
    sel.set_selected_drawing(Some(did));
    s.set_selection(sel).expect("select shape");
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 1);

    let out = exec(&mut s, "edit.deleteForward", json!({ "unit": "char" }))
        .expect("deleteForward removes shape");
    assert!(out.changed);
    assert_eq!(s.selection().selected_drawing(), None);
    assert_eq!(count_drawings_in_story(&s, &StoryScope::Body), 0);
    assert_eq!(para_texts(&s), vec!["Keep".to_owned()]);
}
