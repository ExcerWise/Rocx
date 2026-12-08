#![forbid(unsafe_code)]

use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::{Value, json};

fn exec(session: &mut EditorSession, id: &str, params: Value) -> Value {
    session
        .execute_command(CommandRequest::new(CommandId::new(id).unwrap(), params))
        .unwrap_or_else(|e| panic!("command `{id}` failed: {e:?}"))
        .data
}

#[test]
fn form_commands_cover_toggle_validate_and_tab_navigation() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // Insert validated text field (tabIndex 2) and checkbox (tabIndex 1) + picture (tabIndex 3).
    let txt_res = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "plainText",
            "alias": "Email",
            "tag": "email",
            "placeholder": "user@example.com",
            "tabIndex": 2,
            "required": true,
            "validation": { "rule": "email" },
            "inline": false
        }),
    );
    let txt_id = txt_res["sdtId"].as_u64().unwrap();

    let chk_res = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "checkbox",
            "alias": "Terms",
            "tag": "terms",
            "checked": false,
            "tabIndex": 1,
            "inline": false
        }),
    );
    let chk_id = chk_res["sdtId"].as_u64().unwrap();

    let pic_res = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "picture",
            "alias": "Avatar",
            "tabIndex": 3,
            "inline": false
        }),
    );
    let pic_id = pic_res["sdtId"].as_u64().unwrap();

    // Verify form.validateAll reports invalid required email.
    let val_before = exec(&mut session, "form.validateAll", json!({}));
    assert_eq!(val_before["valid"], json!(false));
    assert_eq!(val_before["errorCount"], json!(1));

    // Fill valid email -> form.validateAll passes.
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": txt_id, "value": "ada@lovelace.org" }),
    );
    let val_after = exec(&mut session, "form.validateAll", json!({}));
    assert_eq!(val_after["valid"], json!(true));

    // Toggle checkbox via form.toggleCheckbox.
    let tog1 = exec(
        &mut session,
        "form.toggleCheckbox",
        json!({ "sdtId": chk_id }),
    );
    assert_eq!(tog1["checked"], json!(true));
    let tog2 = exec(
        &mut session,
        "form.toggleCheckbox",
        json!({ "sdtId": chk_id }),
    );
    assert_eq!(tog2["checked"], json!(false));

    // Update properties via form.setProperties.
    exec(
        &mut session,
        "form.setProperties",
        json!({
            "sdtId": txt_id,
            "alias": "PrimaryEmail",
            "tabIndex": 5,
            "required": false
        }),
    );
    let listed = exec(&mut session, "form.listControls", json!({}));
    let list_arr = listed["controls"].as_array().unwrap();
    assert_eq!(list_arr.len(), 3);
    assert_eq!(list_arr[0]["sdtId"], json!(chk_id));
    assert_eq!(list_arr[1]["sdtId"], json!(pic_id));
    assert_eq!(list_arr[2]["sdtId"], json!(txt_id));
    assert_eq!(list_arr[2]["alias"], json!("PrimaryEmail"));

    // Navigate forward and backward in tabIndex order.
    let nav1 = exec(
        &mut session,
        "form.nextField",
        json!({ "fromSdtId": chk_id }),
    );
    assert_eq!(nav1["sdtId"], json!(pic_id));
    let nav2 = exec(&mut session, "form.nextField", json!({}));
    assert_eq!(nav2["sdtId"], json!(txt_id));
    let prev1 = exec(&mut session, "form.prevField", json!({}));
    assert_eq!(prev1["sdtId"], json!(pic_id));

    // Toggle designMode.
    let dm_on = exec(&mut session, "form.designMode", json!({}));
    assert_eq!(dm_on["designMode"], json!(true));
    let dm_off = exec(&mut session, "form.designMode", json!({ "enabled": false }));
    assert_eq!(dm_off["designMode"], json!(false));

    // Remove control via form.removeControl.
    exec(
        &mut session,
        "form.removeControl",
        json!({ "sdtId": pic_id }),
    );
    let after_rm = exec(&mut session, "form.listControls", json!({}));
    assert_eq!(after_rm["controls"].as_array().unwrap().len(), 2);
}

#[test]
fn form_commands_edge_cases_protection_pictures_validation_and_undo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // 1) Signature kind rejection on insert.contentControl & form.setProperties.
    let sig_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "kind": "signatureLine" }),
        ))
        .unwrap_err();
    assert!(format!("{sig_err:?}").contains("signature"));

    // 2) Picture control populated with base64 1x1 PNG.
    let pic_id = exec(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "picture", "alias": "Photo", "tabIndex": 2, "inline": false }),
    )["sdtId"]
        .as_u64()
        .unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({
            "sdtId": pic_id,
            "kind": "picture",
            "bytesBase64": png_b64,
            "contentType": "image/png",
            "altText": "Profile"
        }),
    );

    // 3) Insert 1x2 table and place checkbox + validated numberRange inside table cells.
    exec(
        &mut session,
        "table.insert",
        json!({ "rows": 1, "cols": 2 }),
    );
    let cell_paras: Vec<_> = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .flat_map(|el| {
            let mut ps = Vec::new();
            fn walk(e: &rocx_store::OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
                if e.kind == rocx_store::NodeKind::TableCell {
                    for c in &e.children {
                        if let Some(ce) = c.as_element()
                            && ce.kind == rocx_store::NodeKind::Paragraph
                        {
                            out.push(ce.id);
                        }
                    }
                }
                for c in &e.children {
                    if let Some(ce) = c.as_element() {
                        walk(ce, out);
                    }
                }
            }
            walk(el, &mut ps);
            ps
        })
        .collect();
    assert!(cell_paras.len() >= 2);
    let cell_chk_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "anchorId": cell_paras[0].0,
            "kind": "checkbox",
            "checked": false,
            "tabIndex": 1,
            "inline": false
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();
    let cell_num_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "anchorId": cell_paras[1].0,
            "kind": "plainText",
            "tabIndex": 3,
            "required": true,
            "validation": { "rule": "numberRange", "min": 10.0, "max": 20.0 },
            "inline": false
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    // Check table-cell listing & numberRange validation failure -> pass.
    let listed = exec(&mut session, "form.listControls", json!({}));
    let arr = listed["controls"].as_array().unwrap();
    assert_eq!(arr[0]["sdtId"], json!(cell_chk_id));
    assert_eq!(arr[0]["inTableCell"], json!(true));
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": cell_num_id, "value": "99" }),
    );
    assert_eq!(
        exec(&mut session, "form.validateAll", json!({}))["valid"],
        json!(false)
    );
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": cell_num_id, "value": "15" }),
    );
    assert_eq!(
        exec(&mut session, "form.validateAll", json!({}))["valid"],
        json!(true)
    );

    // 4) Design mode state synced with snapshot and can_execute.
    let dm_cmd = CommandId::new("form.designMode").unwrap();
    assert!(!session.can_execute(&dm_cmd).active);
    exec(&mut session, "form.designMode", json!({ "enabled": true }));
    assert!(session.can_execute(&dm_cmd).active);
    assert!(session.snapshot().form_design_mode);

    // 5) Under Forms protection, form.toggleCheckbox succeeds while form.removeControl is disabled.
    session
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetDocumentProtection {
                edit: rocx_store::DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let toggle_cmd = CommandId::new("form.toggleCheckbox").unwrap();
    let rm_cmd = CommandId::new("form.removeControl").unwrap();
    assert!(session.can_execute(&toggle_cmd).enabled);
    assert!(!session.can_execute(&rm_cmd).enabled);
    let toggled = exec(
        &mut session,
        "form.toggleCheckbox",
        json!({ "sdtId": cell_chk_id }),
    );
    assert_eq!(toggled["checked"], json!(true));

    // Unprotect -> remove -> undo restores control.
    session
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetDocumentProtection {
                edit: rocx_store::DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    exec(
        &mut session,
        "form.removeControl",
        json!({ "sdtId": cell_chk_id, "keepContent": false }),
    );
    assert_eq!(
        exec(&mut session, "form.listControls", json!({}))["controls"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    exec(&mut session, "edit.undo", json!({}));
    assert_eq!(
        exec(&mut session, "form.listControls", json!({}))["controls"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn forms_protection_allows_filling_controls_but_blocks_structural_mutations() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let anchor_id = session.ordered_selection().start.paragraph_id.0;

    let txt_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "plainText",
            "alias": "FullName",
            "tag": "full_name",
            "placeholder": "Name",
            "inline": false
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    let dd_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "dropdown",
            "alias": "Tier",
            "items": [
                { "displayText": "Standard", "value": "std" },
                { "displayText": "Pro", "value": "pro" }
            ],
            "inline": false
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    let locked_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "plainText",
            "alias": "ReadOnlyCode",
            "lock": "contentLocked",
            "inline": false
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    // Enforce Forms protection.
    session
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetDocumentProtection {
                edit: rocx_store::DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    // Direct execute_command with explicit sdtId / anchorId must fail under Forms protection
    // for structural form operations.
    let prop_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("form.setProperties").unwrap(),
            json!({ "sdtId": txt_id, "alias": "Hijacked" }),
        ))
        .unwrap_err();
    assert!(matches!(
        prop_err,
        rocx_commands::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    let remove_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("form.removeControl").unwrap(),
            json!({ "sdtId": txt_id, "keepContent": true }),
        ))
        .unwrap_err();
    assert!(matches!(
        remove_err,
        rocx_commands::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    let insert_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.contentControl").unwrap(),
            json!({ "anchorId": anchor_id, "kind": "plainText", "inline": false }),
        ))
        .unwrap_err();
    assert!(matches!(
        insert_err,
        rocx_commands::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    // Selecting the non-locked plainText SDT makes insert.setContentControlValue available and executable.
    let set_val_cmd = CommandId::new("insert.setContentControlValue").unwrap();
    let focused_unlocked = exec(
        &mut session,
        "form.nextField",
        json!({ "fromSdtId": locked_id }),
    );
    assert_ne!(focused_unlocked["sdtId"], json!(locked_id));
    assert!(
        session.can_execute(&set_val_cmd).enabled,
        "non-locked text control must be fillable under Forms protection"
    );

    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": txt_id, "value": "Grace Hopper" }),
    );
    exec(
        &mut session,
        "insert.setContentControlValue",
        json!({ "sdtId": dd_id, "kind": "list", "value": "Pro" }),
    );

    // Content-locked SDT remains disabled for value edits.
    let focused_locked = exec(
        &mut session,
        "form.nextField",
        json!({ "fromSdtId": txt_id }),
    );
    assert_eq!(focused_locked["sdtId"], json!(locked_id));
    assert!(!session.can_execute(&set_val_cmd).enabled);
    assert!(
        session
            .execute_command(CommandRequest::new(
                set_val_cmd,
                json!({ "sdtId": locked_id, "value": "Bypass" }),
            ))
            .is_err()
    );

    // Verify filled values stuck and alias was not altered.
    let controls = exec(&mut session, "form.listControls", json!({}))["controls"]
        .as_array()
        .unwrap()
        .clone();
    let txt_entry = controls
        .iter()
        .find(|c| c["sdtId"] == json!(txt_id))
        .unwrap();
    assert_eq!(txt_entry["alias"], json!("FullName"));
    assert_eq!(txt_entry["value"], json!("Grace Hopper"));
    let dd_entry = controls
        .iter()
        .find(|c| c["sdtId"] == json!(dd_id))
        .unwrap();
    assert_eq!(dd_entry["value"], json!("Pro"));
}

#[test]
fn form_remove_control_repairs_dangling_selection_after_navigating_into_block_sdt() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let cc_id = exec(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "plainText", "alias": "Solo", "inline": false }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    // Navigate into the sole block SDT (places selection on the paragraph inside <w:sdtContent>).
    let nav = exec(&mut session, "form.nextField", json!({}));
    assert_eq!(nav["sdtId"], json!(cc_id));

    // Removing that block SDT must repair selection so subsequent edits succeed cleanly.
    exec(
        &mut session,
        "form.removeControl",
        json!({ "sdtId": cc_id }),
    );
    assert_eq!(session.selection().selected_sdt(), None);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Surviving paragraph edit" }),
    );
    let text_out = exec(&mut session, "doc.getText", json!({}));
    assert!(
        text_out["text"]
            .as_str()
            .unwrap()
            .contains("Surviving paragraph edit")
    );
}

#[test]
fn form_remove_control_normalizes_clamped_selection_after_removing_inline_sdt() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Hi" }));
    let cc_id = exec(
        &mut session,
        "insert.contentControl",
        json!({
            "kind": "plainText",
            "alias": "InlineTag",
            "inline": true,
            "start": 2,
            "end": 2,
            "placeholder": "LongInlineValueHere"
        }),
    )["sdtId"]
        .as_u64()
        .unwrap();

    // Place the caret inside the inline SDT past the surviving `"Hi"` prefix length (2).
    exec(
        &mut session,
        "doc.setSelection",
        json!({ "paragraphIndex": 0, "anchorOffset": 15 }),
    );
    assert_eq!(session.selection().anchor().utf16_offset, 15);

    // Removing the inline SDT with keepContent=false shrinks the surviving paragraph to length 2;
    // selection offsets must be clamped so subsequent inline inserts at the caret succeed cleanly.
    exec(
        &mut session,
        "form.removeControl",
        json!({ "sdtId": cc_id, "keepContent": false }),
    );
    assert_eq!(session.selection().selected_sdt(), None);
    assert!(
        session.selection().anchor().utf16_offset <= 2,
        "expected clamped utf16_offset <= 2, got {}",
        session.selection().anchor().utf16_offset
    );

    exec(
        &mut session,
        "insert.contentControl",
        json!({ "kind": "plainText", "alias": "Replacement", "inline": true }),
    );
    exec(&mut session, "edit.insertText", json!({ "text": "!" }));
    let text_out = exec(&mut session, "doc.getText", json!({}));
    assert!(text_out["text"].as_str().unwrap().contains("Hi!"));
}
