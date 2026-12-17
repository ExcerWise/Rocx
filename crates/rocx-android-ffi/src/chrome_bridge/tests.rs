use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::{Value, json};

use super::{
    accessibility_tree_json, classic_menus_projection, classic_toolbars_projection,
    execute_slot_action, qat_slots_projection, ribbon_projection, set_locale,
    side_pane_snapshot_json, translate_key,
};
use crate::error::AndroidFfiError;

fn blank_session() -> EditorSession {
    EditorSession::new_blank(SessionConfig::default()).expect("blank session")
}

#[test]
fn ribbon_classic_qat_projections_and_locale_work() {
    let mut s = blank_session();

    let ribbon = ribbon_projection(&s);
    assert!(
        ribbon
            .iter()
            .any(|t| t.id == "home" && t.visible && !t.contextual)
    );
    assert!(
        ribbon
            .iter()
            .any(|t| t.id == "table" && t.contextual && !t.visible)
    );

    let menus = classic_menus_projection(&s);
    assert!(menus.iter().any(|m| m.id == "file" && !m.items.is_empty()));

    let toolbars = classic_toolbars_projection(&s);
    assert!(!toolbars.is_empty());

    let default_qat = qat_slots_projection(&s, &[]);
    assert_eq!(default_qat.len(), 5);

    let custom_qat = qat_slots_projection(
        &s,
        &[
            "text.bold".to_owned(),
            "unknown.slot".to_owned(),
            "text.bold".to_owned(),
        ],
    );
    assert_eq!(custom_qat.len(), 1);
    assert_eq!(custom_qat[0].id, "text.bold");

    // Slot dispatch works and toggles chrome mode.
    let (out_json, _) = execute_slot_action(&mut s, "view.chrome_mode", None).expect("chrome");
    assert!(out_json.contains("classic"));
    let (bold_json, _) = execute_slot_action(&mut s, "text.bold", None).expect("bold");
    assert!(bold_json.contains("text.bold"));
    assert!(matches!(
        execute_slot_action(&mut s, "missing.slot", None),
        Err(AndroidFfiError::InvalidInput { .. })
    ));

    // Locale switching returns is_rtl accurately and translates keys.
    assert!(set_locale(&mut s, "ar-EG"));
    let ar_save = translate_key(&s, "toolbar.save");
    assert!(!ar_save.is_empty());
    assert!(!set_locale(&mut s, "en-US"));
    assert_eq!(translate_key(&s, "toolbar.save"), "Save");
}

#[test]
fn all_eight_side_panes_and_a11y_tree_snapshot_work() {
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let mut s = blank_session();
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": "Heading One" }),
    ))
    .expect("insert");
    s.execute_command(CommandRequest::new(
        CommandId::new("paragraph.format").expect("cmd"),
        json!({ "outlineLevel": 0 }),
    ))
    .expect("set outline level");
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.splitParagraph").expect("cmd"),
        json!({}),
    ))
    .expect("split");
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": "Body text" }),
    ))
    .expect("body");
    s.execute_command(CommandRequest::new(
        CommandId::new("comment.create").expect("cmd"),
        json!({ "text": "Review comment" }),
    ))
    .expect("comment");

    // Insert image first to verify image_settings when a drawing is selected.
    crate::input_bridge::insert_image_bytes(&mut s, TINY_PNG, "shot.png", Some("Hero"))
        .expect("insert img");
    let img_json: Value =
        serde_json::from_str(&side_pane_snapshot_json(&mut s, "image_settings").expect("img"))
            .expect("json");
    assert_eq!(img_json["hasSelection"], true);
    assert_eq!(img_json["altText"], "Hero");

    // Insert table so caret sits inside table and contextual Table tab + table_settings activate.
    s.execute_command(CommandRequest::new(
        CommandId::new("table.insert").expect("cmd"),
        json!({ "rows": 2, "cols": 2 }),
    ))
    .expect("table");

    let ribbon = ribbon_projection(&s);
    assert!(ribbon.iter().any(|t| t.id == "table" && t.visible));

    for pane in [
        "navigation",
        "styles",
        "style_inspector",
        "comments",
        "reviewing",
        "version_history",
        "image_settings",
        "table_settings",
    ] {
        let raw = side_pane_snapshot_json(&mut s, pane).expect("pane json");
        let val: Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(val["paneId"], pane);
    }

    let tbl_json: Value =
        serde_json::from_str(&side_pane_snapshot_json(&mut s, "table_settings").expect("tbl"))
            .expect("json");
    assert_eq!(tbl_json["hasSelection"], true);

    let ver_json: Value =
        serde_json::from_str(&side_pane_snapshot_json(&mut s, "version_history").expect("ver"))
            .expect("json");
    assert_eq!(ver_json["hasVersionStore"], false);

    assert!(matches!(
        side_pane_snapshot_json(&mut s, "nonexistent_pane"),
        Err(AndroidFfiError::InvalidInput { .. })
    ));

    // Accessibility tree for page 0 includes heading, paragraph, and table.
    let a11y_raw = accessibility_tree_json(&mut s, 0).expect("a11y tree");
    let a11y: Value = serde_json::from_str(&a11y_raw).expect("valid json");
    let nodes = a11y["nodes"].as_array().expect("nodes array");
    assert!(nodes.iter().any(|n| n["role"] == "heading"));
    assert!(nodes.iter().any(|n| n["role"] == "table"));

    assert!(matches!(
        accessibility_tree_json(&mut s, 99),
        Err(AndroidFfiError::InvalidInput { .. })
    ));
}

#[test]
fn tracked_changes_styles_image_transforms_and_a11y_list_link_image_work() {
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let mut s = blank_session();

    // Host-handled dialog slot with command == None returns hostDispatch payload.
    let (host_json, mutated) =
        execute_slot_action(&mut s, "styles.inspector", None).expect("host slot");
    assert!(!mutated);
    assert!(host_json.contains("hostDispatch"));

    // Create custom style inheriting from Normal and apply it + direct bold.
    s.execute_command(CommandRequest::new(
        CommandId::new("style.create").expect("cmd"),
        json!({ "styleId": "CustomNote", "name": "Custom Note", "basedOn": "Normal" }),
    ))
    .expect("create style");
    s.execute_command(CommandRequest::new(
        CommandId::new("style.apply").expect("cmd"),
        json!({ "styleId": "CustomNote" }),
    ))
    .expect("apply style");
    s.execute_command(CommandRequest::new(
        CommandId::new("text.bold").expect("cmd"),
        json!({ "value": true }),
    ))
    .expect("bold");
    s.execute_command(CommandRequest::new(
        CommandId::new("paragraph.align").expect("cmd"),
        json!({ "align": "center" }),
    ))
    .expect("align");
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": "Bullet item" }),
    ))
    .expect("insert bullet");

    let insp: Value = serde_json::from_str(
        &side_pane_snapshot_json(&mut s, "style_inspector").expect("inspector"),
    )
    .expect("json");
    assert_eq!(insp["paragraphStyleId"], "CustomNote");
    assert_eq!(insp["hasDirectFormatting"], true);

    s.execute_command(CommandRequest::new(
        CommandId::new("paragraph.listToggle").expect("cmd"),
        json!({ "kind": "bullet" }),
    ))
    .expect("bullet");
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.splitParagraph").expect("cmd"),
        json!({}),
    ))
    .expect("split");
    s.execute_command(CommandRequest::new(
        CommandId::new("insert.hyperlink").expect("cmd"),
        json!({ "url": "https://example.com", "text": "Example" }),
    ))
    .expect("link");

    crate::input_bridge::insert_image_bytes(&mut s, TINY_PNG, "pic.png", Some("Alt")).expect("img");
    let did = s.selection().selected_drawing().expect("drawing id").0;
    s.execute_command(CommandRequest::new(
        CommandId::new("image.wrap").expect("cmd"),
        json!({ "drawingId": did, "mode": "square" }),
    ))
    .expect("wrap");
    s.execute_command(CommandRequest::new(
        CommandId::new("image.crop").expect("cmd"),
        json!({ "drawingId": did, "left": 10_000, "top": 0, "right": 10_000, "bottom": 0 }),
    ))
    .expect("crop");
    let img_pane: Value =
        serde_json::from_str(&side_pane_snapshot_json(&mut s, "image_settings").expect("img pane"))
            .expect("json");
    assert_eq!(img_pane["wrapStyle"], "square");

    let a11y: Value =
        serde_json::from_str(&accessibility_tree_json(&mut s, 0).expect("a11y")).expect("json");
    let nodes = a11y["nodes"].as_array().expect("nodes");
    assert!(nodes.iter().any(|n| n["role"] == "list_item"));
    assert!(nodes.iter().any(|n| {
        n["children"].as_array().is_some_and(|ch| {
            ch.iter()
                .any(|c| c["role"] == "link" || c["role"] == "image")
        })
    }));

    // Enable track changes and insert tracked text, then verify reviewing pane.
    s.execute_command(CommandRequest::new(
        CommandId::new("review.toggleTrackChanges").expect("cmd"),
        json!({}),
    ))
    .expect("track");
    s.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").expect("cmd"),
        json!({ "text": " Tracked" }),
    ))
    .expect("tracked text");
    let rev: Value =
        serde_json::from_str(&side_pane_snapshot_json(&mut s, "reviewing").expect("rev"))
            .expect("json");
    assert_eq!(rev["trackChanges"], true);
    assert!(!rev["groups"].as_array().expect("groups").is_empty());
}
