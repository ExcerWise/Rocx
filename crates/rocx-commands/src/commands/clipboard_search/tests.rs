use rocx_contracts::CommandId;
use rocx_layout::CaretPosition;
use rocx_store::{NodeKind, OoxmlPackage, StoryScope, TransactionOptions, TreeDocOp};
use serde_json::json;

use crate::commands::CommandRequest;
use crate::error::CommandError;
use crate::limits::MAX_CLIPBOARD_IMAGE_BYTES;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

#[test]
fn postal_control_typing_and_paste() {
    for paste in [false, true] {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let paragraph_id = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session.execute_command(CommandRequest::new(CommandId::new("insert.contentControl").unwrap(),json!({"kind":"plainText","inline":true,"validation":{"rule":"zipCode","country":"PT"}}))).unwrap();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        if paste {
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.paste").unwrap(),
                    json!({"plainText":"1000001"}),
                ))
                .unwrap();
        } else {
            for ch in "1000001".chars() {
                session
                    .execute_command(CommandRequest::new(
                        CommandId::new("edit.insertText").unwrap(),
                        json!({"text":ch.to_string()}),
                    ))
                    .unwrap();
            }
        }
        let fields = rocx_store::list_document_content_controls(session.package());
        assert_eq!(fields[0].current_value, "1000-001", "paste={paste}");
        assert_eq!(session.ordered_selection().start.utf16_offset, 8);
    }
}

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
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
fn doc_replace_commands_allow_comments_scope_under_comments_protection_and_step_doc_and_comments() {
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
