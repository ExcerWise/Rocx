use rocx_layout::CaretPosition;
use rocx_store::{
    OoxmlPackage, OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp,
    project_final_paragraph_text,
};

use super::{ClipboardPayload, PasteMode, export_selection_to_clipboard, import_clipboard_payload};
use crate::error::CommandError;
use crate::limits::{MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_DEPTH, MAX_CLIPBOARD_NODES};
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn blank_session() -> EditorSession {
    EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
        .expect("blank session")
}

fn body_para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
    session.store().body().index().paragraphs().to_vec()
}

fn body_para_text(session: &EditorSession, idx: usize) -> String {
    let part = session.package().main_part();
    let pid = body_para_ids(session)[idx];
    let elem = rocx_store::ops::find_element_in_part(part, pid).expect("paragraph");
    project_final_paragraph_text(elem)
}

fn assert_hostile_html_sanitized() {
    let tiny_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);
    let hostile_html = format!(
        "<html><body><!--StartFragment-->\
             <p onclick=\"alert(1)\"><b>SafeBold</b><i>SafeItalic</i>\
             <script>stealCookies()</script>\
             <iframe src=\"https://evil.test\"></iframe>\
             <a href=\"javascript:alert(1)\">BadLink</a>\
             <a href=\"https://good.example/path\">GoodLink</a>\
             <img src=\"https://evil.example/a.png\">\
             <img src=\"http://evil.example/b.png\">\
             <img src=\"file:///etc/passwd\">\
             <img src=\"\\\\fileserver\\share\\x.png\">\
             <img src=\"data:image/png;base64,{tiny_b64}\"></p>\
             <!--EndFragment--></body></html>"
    );
    let mut html_dst = blank_session();
    import_clipboard_payload(
        &mut html_dst,
        &ClipboardPayload {
            word_html: Some(hostile_html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste sanitized html");

    let p0_html = &html_dst.package().main_part();
    let text = body_para_text(&html_dst, 0);
    assert!(text.contains("SafeBold"));
    assert!(text.contains("SafeItalic"));
    assert!(text.contains("BadLink"));
    assert!(text.contains("GoodLink"));
    assert!(!text.contains("stealCookies"));
    assert!(!text.contains("alert(1)"));
    let xml = String::from_utf8(rocx_store::serialize_ooxml_part(p0_html).expect("serialize"))
        .expect("utf8");
    assert!(!xml.contains("javascript:"));
    assert!(!xml.contains("evil.example"));
    assert!(!xml.contains("fileserver"));
    let media_parts: Vec<_> = html_dst
        .package()
        .raw_parts()
        .keys()
        .filter(|id| id.as_str().starts_with("word/media/"))
        .collect();
    assert_eq!(media_parts.len(), 1);
    assert_eq!(html_dst.store().body().index().drawings().len(), 1);
    let rels: Vec<_> = html_dst
        .package()
        .relationships()
        .for_owner(Some(html_dst.package().main_part_id()))
        .iter()
        .filter(|r| r.target_mode == rocx_store::TargetMode::External)
        .collect();
    assert_eq!(rels.len(), 1);
    assert_eq!(rels[0].raw_target, "https://good.example/path");
}

#[test]
fn ooxml_and_word_html_copy_paste_preserves_formatting_and_strips_hostile_html() {
    let mut src = blank_session();
    let p0 = body_para_ids(&src)[0];
    let main_part_id = src.package().main_part_id().clone();
    src.transact_story(
        StoryScope::Body,
        vec![
            TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "BoldItalic Link".to_owned(),
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 4,
                properties: vec![OoxmlProperty::flag("b")],
            },
            TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 4,
                end: 10,
                properties: vec![OoxmlProperty::flag("i")],
            },
            TreeDocOp::InsertHyperlink {
                paragraph_id: p0,
                start: 11,
                end: 15,
                url: Some("https://example.org/docs".to_owned()),
                anchor: None,
                tooltip: None,
            },
            TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 1,
                cols: 2,
                column_widths_twips: None,
                style_id: None,
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("populate source doc");

    let tbl_paras = body_para_ids(&src);
    let cell0_p = tbl_paras[1];
    let cell1_p = tbl_paras[2];
    src.transact_story(
        StoryScope::Body,
        vec![
            TreeDocOp::InsertText {
                paragraph_id: cell0_p,
                offset: 0,
                text: "A1".to_owned(),
            },
            TreeDocOp::InsertText {
                paragraph_id: cell1_p,
                offset: 0,
                text: "B1".to_owned(),
            },
        ],
        TransactionOptions::interactive(),
    )
    .expect("fill cells");

    src.set_selection(
        DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: cell1_p,
                utf16_offset: 2,
            },
        )
        .expect("selection"),
    )
    .expect("set multi-block selection");
    let payload = export_selection_to_clipboard(&src).expect("export clipboard");
    assert!(
        payload
            .plain_text
            .as_deref()
            .unwrap_or("")
            .contains("BoldItalic Link")
    );
    let html = payload.word_html.as_deref().expect("word_html");
    assert!(html.contains("<!--StartFragment-->"));
    assert!(html.contains("<!--EndFragment-->"));
    assert!(html.contains("https://example.org/docs"));
    assert!(html.contains("<table"));
    let ooxml = payload.ooxml_fragment.as_deref().expect("ooxml_fragment");
    assert!(ooxml.contains("<w:b/>"));
    assert!(ooxml.contains("<w:i/>"));
    assert!(ooxml.contains("<w:tbl"));
    assert!(ooxml.contains("https://example.org/docs"));

    let mut dst = blank_session();
    import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
        .expect("paste ooxml");
    assert!(body_para_text(&dst, 0).contains("BoldItalic Link"));
    assert!(!dst.store().body().index().tables().is_empty());

    assert_hostile_html_sanitized();

    let mut img_dst = blank_session();
    import_clipboard_payload(
        &mut img_dst,
        &ClipboardPayload {
            png_bytes: Some(TINY_PNG_BYTES.to_vec()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste raw png");
    assert_eq!(img_dst.store().body().index().drawings().len(), 1);
}

#[test]
fn table_cell_selection_copy_merged_html_table_and_mid_para_paste_work() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertTable {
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
    let tbl_id = session.store().body().index().tables()[0];
    let part = session.package().main_part();
    let tbl = rocx_store::ops::find_element_in_part(part, tbl_id).expect("table");
    let mut tc_ids = Vec::new();
    for child in &tbl.children {
        if let Some(tr) = child.as_element() {
            for tc in &tr.children {
                if let Some(tce) = tc
                    .as_element()
                    .filter(|e| e.kind == rocx_store::NodeKind::TableCell)
                {
                    tc_ids.push(tce.id);
                }
            }
        }
    }
    let paras = body_para_ids(&session);
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: paras[1],
                    offset: 0,
                    text: "Left".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: paras[2],
                    offset: 0,
                    text: "Right".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("fill cells");
    session.selection_mut_direct().set_table_cells(tc_ids);
    let clip = export_selection_to_clipboard(&session).expect("export cells");
    assert_eq!(clip.plain_text.as_deref(), Some("Left\tRight"));

    let mut merged_dst = blank_session();
    let merged_html = "<!--StartFragment--><table><tr><td colspan=\"2\" style=\"background-color:#AABBCC;\">Merged</td></tr><tr><td>X</td><td>Y</td></tr></table><!--EndFragment-->".to_owned();
    import_clipboard_payload(
        &mut merged_dst,
        &ClipboardPayload {
            word_html: Some(merged_html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste merged html table");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(merged_dst.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains("gridSpan"));
    assert!(xml.contains("AABBCC"));

    let mut mid = blank_session();
    let mp0 = body_para_ids(&mid)[0];
    let part_id = mid.package().main_part_id().clone();
    mid.transact_story(
        StoryScope::Body,
        vec![TreeDocOp::InsertText {
            paragraph_id: mp0,
            offset: 0,
            text: "HelloWorld".to_owned(),
        }],
        TransactionOptions::interactive(),
    )
    .expect("insert HelloWorld");
    mid.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: mp0,
            utf16_offset: 5,
        },
    ))
    .expect("mid caret");
    import_clipboard_payload(
        &mut mid,
        &ClipboardPayload {
            plain_text: Some("A\nB".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("mid-para multiline paste");
    assert_eq!(body_para_text(&mid, 0), "HelloA");
    assert_eq!(body_para_text(&mid, 1), "BWorld");
}

#[test]
fn clipboard_blocks_html_bombs_xxe_fragments_and_oversized_payloads() {
    let mut session = blank_session();

    // 1. Deeply nested HTML bomb (> MAX_CLIPBOARD_HTML_DEPTH = 64).
    let open = "<div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
    let close = "</div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
    let deep_html = format!("<!--StartFragment-->{open}boom{close}<!--EndFragment-->");
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(deep_html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
    ));

    // 2. Excess HTML node bomb (> MAX_CLIPBOARD_NODES = 50_000).
    let many_nodes = "<span>x</span>".repeat(MAX_CLIPBOARD_NODES + 5);
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(many_nodes),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
    ));

    // 3. DTD / XXE OOXML fragment and HTML entity bomb.
    let xxe_ooxml = r#"<?xml version="1.0"?>
            <!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body><w:p><w:r><w:t>&xxe;</w:t></w:r></w:p></w:body>
            </w:document>"#;
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            ooxml_fragment: Some(xxe_ooxml.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::BadRequest(_) | CommandError::Rejected(_) | CommandError::Engine(_)
    ));

    let entity_html = "<!DOCTYPE html [<!ENTITY a 'aaaaaaaa'>]><p>&a;</p>";
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(entity_html.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::BadRequest(_) | CommandError::PayloadTooLarge(_)
    ));

    // 4. Oversized payload (> MAX_CLIPBOARD_BYTES).
    let huge = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
    let err = import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            plain_text: Some(huge),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .unwrap_err();
    assert!(matches!(err, CommandError::PayloadTooLarge(_)));
}

#[test]
fn paste_modes_respect_source_merge_and_keep_text_only() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let main_part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Dest".to_owned(),
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 0,
                    end: 4,
                    properties: vec![
                        OoxmlProperty::with_attrs(
                            "rFonts",
                            [("ascii", "Georgia"), ("hAnsi", "Georgia")],
                        ),
                        OoxmlProperty::val("sz", "28"),
                    ],
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup dest");
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: p0,
                utf16_offset: 4,
            },
        ))
        .expect("caret at end");

    let payload = ClipboardPayload {
            plain_text: Some("Src".to_owned()),
            word_html: Some(
                "<!--StartFragment--><p><span style=\"font-family: Impact; font-size: 20pt; font-weight: bold;\">Src</span></p><!--EndFragment-->".to_owned(),
            ),
            ..Default::default()
        };

    import_clipboard_payload(&mut session, &payload, PasteMode::KeepTextOnly)
        .expect("paste keep text only");
    assert_eq!(body_para_text(&session, 0), "DestSrc");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(!xml.contains("Impact"));

    assert!(session.undo().is_some());
    import_clipboard_payload(&mut session, &payload, PasteMode::MergeFormatting)
        .expect("paste merge formatting");
    let xml_merge = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml_merge.contains("Georgia"));
    assert!(!xml_merge.contains("Impact"));
    assert!(xml_merge.contains("<w:b/>") || xml_merge.contains("<w:b "));
}

#[test]
fn single_image_copy_exports_png_and_paste_embeds_media_and_single_undo() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let change = session
        .transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: TINY_PNG_BYTES.to_vec(),
                name: "Pic1".to_owned(),
                alt_text: Some("Pixel".to_owned()),
                anchor: None,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert png");
    let drawing_id = *change
        .created_nodes
        .iter()
        .find(|&&id| {
            rocx_store::ops::find_element_in_part(session.package().main_part(), id)
                .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
        })
        .expect("drawing id");
    session
        .selection_mut_direct()
        .set_selected_drawing(Some(drawing_id));
    let exported = export_selection_to_clipboard(&session).expect("export drawing");
    assert_eq!(exported.png_bytes.as_deref(), Some(TINY_PNG_BYTES));

    let mut dst = blank_session();
    import_clipboard_payload(
        &mut dst,
        &ClipboardPayload {
            plain_text: Some("Line1\r\nLine2😀".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("multiline paste");
    assert_eq!(body_para_text(&dst, 0), "Line1");
    assert_eq!(body_para_text(&dst, 1), "Line2😀");
    assert!(
        dst.undo().is_some(),
        "single undo step must undo multi-paragraph paste"
    );
    assert_eq!(body_para_ids(&dst).len(), 1);
    assert_eq!(body_para_text(&dst, 0), "");
}

fn assert_single_undo_image_paste() {
    let tiny_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);
    let mut img_session = blank_session();
    let html_img = format!(
        "<!--StartFragment--><p>Hello <img src=\"data:image/png;base64,{tiny_b64}\"/> World</p><!--EndFragment-->"
    );
    import_clipboard_payload(
        &mut img_session,
        &ClipboardPayload {
            word_html: Some(html_img),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste text+image+text");
    assert_eq!(img_session.store().body().index().drawings().len(), 1);
    assert_eq!(body_para_text(&img_session, 0), "Hello \u{FFFC} World");
    assert!(img_session.undo().is_some());
    assert!(!img_session.snapshot().can_undo);
    assert_eq!(body_para_text(&img_session, 0), "");
    assert_eq!(img_session.store().body().index().drawings().len(), 0);
    assert!(
        !img_session
            .package()
            .raw_parts()
            .keys()
            .any(|k| k.as_str().starts_with("word/media/"))
    );
    assert!(img_session.redo().is_some());
    assert_eq!(body_para_text(&img_session, 0), "Hello \u{FFFC} World");
}

fn assert_single_undo_multipara_link_paste() {
    let mut link_session = blank_session();
    let html_links = "<!--StartFragment--><p>See <a href=\"https://example.org\">link</a></p><p>Next</p><!--EndFragment-->".to_owned();
    import_clipboard_payload(
        &mut link_session,
        &ClipboardPayload {
            word_html: Some(html_links),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste multi-para+link");
    assert_eq!(body_para_ids(&link_session).len(), 2);
    assert_eq!(body_para_text(&link_session, 0), "See link");
    assert_eq!(body_para_text(&link_session, 1), "Next");
    assert!(link_session.undo().is_some());
    assert!(!link_session.snapshot().can_undo);
    assert_eq!(body_para_ids(&link_session).len(), 1);
    assert_eq!(body_para_text(&link_session, 0), "");
}

fn assert_direct_import_error_rollback() {
    let mut locked = blank_session();
    let p0 = body_para_ids(&locked)[0];
    let part_id = locked.package().main_part_id().clone();
    locked
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertContentControl {
                anchor_id: p0,
                range: None,
                kind: rocx_store::ContentControlKind::RichText,
                alias: None,
                tag: Some("locked".to_owned()),
                lock: Some(rocx_store::ContentControlLock::ContentLocked),
                placeholder: None,
                tab_index: None,
                required: false,
                validation: None,
                insert_after: true,
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert locked sdt");
    let sdt_p = *body_para_ids(&locked).last().expect("sdt para");
    locked
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: sdt_p,
                utf16_offset: 0,
            },
        ))
        .expect("select inside locked sdt");
    locked.lifecycle_mut().dirty = false;
    let rev_before = locked.store().revision();
    let sel_before = locked.selection().clone();
    let err = import_clipboard_payload(
        &mut locked,
        &ClipboardPayload {
            plain_text: Some("ShouldFail".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .unwrap_err();
    assert!(matches!(err, CommandError::Rejected(_)));
    assert_eq!(locked.store().revision(), rev_before);
    assert!(!locked.lifecycle().dirty);
    assert_eq!(locked.selection(), &sel_before);
}

fn assert_mid_materialization_error_rollback() {
    let mut mid_fail = blank_session();
    mid_fail.lifecycle_mut().dirty = false;
    let rev0 = mid_fail.store().revision();
    let sel0 = mid_fail.selection().clone();
    let bad_doc = super::ClipDocument {
        blocks: vec![
            super::ClipBlock::Paragraph(super::ClipParagraph {
                ppr: Vec::new(),
                items: vec![
                    super::ClipInline::Run {
                        text: "OK".to_owned(),
                        rpr: Vec::new(),
                        link: None,
                    },
                    super::ClipInline::Image(super::ClipImage {
                        bytes: TINY_PNG_BYTES.to_vec(),
                        content_type: "image/png".to_owned(),
                        width_emu: 914_400,
                        height_emu: 914_400,
                        name: "Tmp".to_owned(),
                        alt_text: None,
                    }),
                ],
            }),
            super::ClipBlock::Paragraph(super::ClipParagraph {
                ppr: Vec::new(),
                items: vec![super::ClipInline::Run {
                    text: "\u{0000}".to_owned(),
                    rpr: Vec::new(),
                    link: None,
                }],
            }),
        ],
    };
    assert!(
        super::materialize_clip_document(&mut mid_fail, &bad_doc, PasteMode::KeepSourceFormatting)
            .is_err()
    );
    assert_eq!(mid_fail.store().revision(), rev0);
    assert!(!mid_fail.lifecycle().dirty);
    assert_eq!(mid_fail.selection(), &sel0);
    assert!(!mid_fail.snapshot().can_undo);
    assert_eq!(mid_fail.store().body().index().drawings().len(), 0);
    assert_eq!(mid_fail.snapshot().word_count, 0);
    assert!(
        !mid_fail
            .package()
            .raw_parts()
            .keys()
            .any(|k| k.as_str().starts_with("word/media/"))
    );
}

#[test]
fn single_undo_reverts_rich_image_and_multipara_link_pastes_and_direct_errors_roll_back() {
    assert_single_undo_image_paste();
    assert_single_undo_multipara_link_paste();
    assert_direct_import_error_rollback();
    assert_mid_materialization_error_rollback();
}

#[test]
fn merged_table_paste_leaves_surviving_caret_for_insert_text() {
    let mut session = blank_session();
    let html = "<!--StartFragment--><table><tr><td>A</td><td>B</td></tr><tr><td colspan=\"2\">C</td></tr></table><!--EndFragment-->".to_owned();
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("paste merged table");

    session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "!" }),
        ))
        .expect("insert text after merged table paste must use surviving cell paragraph");

    let focus_pid = session.selection().focus().paragraph_id;
    let p = rocx_store::ops::find_element_in_part(session.package().main_part(), focus_pid)
        .expect("surviving paragraph");
    assert_eq!(project_final_paragraph_text(p), "C!");
}

#[test]
fn hyperlink_paste_allows_unlinked_offsets_and_avoids_nested_links() {
    let mut session = blank_session();
    let p0 = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    session
        .transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Existing and tail".to_owned(),
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 0,
                    end: 8,
                    url: Some("https://first.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("setup existing hyperlink");

    // 1. Paste hyperlink at unlinked offset 17 (end of "Existing and tail") -> BOTH links exist!
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 17,
            },
        ))
        .expect("unlinked caret");
    import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p> <a href=\"https://example.org\">Link</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste link at unlinked offset");
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert_eq!(xml.matches("<w:hyperlink").count(), 2);
    let ext_rels: Vec<_> = session
        .package()
        .relationships()
        .for_owner(Some(&part_id))
        .iter()
        .filter(|r| r.target_mode == rocx_store::TargetMode::External)
        .collect();
    assert_eq!(ext_rels.len(), 2);

    // 2. Paste hyperlink INSIDE existing hyperlink [0..8) at offset 4 -> avoids nested <w:hyperlink>.
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: 4,
            },
        ))
        .expect("inside existing hyperlink");
    import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p><a href=\"https://nested.example\">Inner</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste inside existing hyperlink without nesting error");
    assert!(body_para_text(&session, 0).contains("ExisInnerting"));
    let xml2 = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert_eq!(xml2.matches("<w:hyperlink").count(), 2);
}

#[test]
fn html_nested_tables_case_insensitive_and_corrupt_data_img_and_ooxml_edge_cases() {
    let tiny_b64 =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);

    // 1. Nested <table>...</table> does not close outer table early; DATA: case-insensitive;
    //    corrupt base64 <img> stripped cleanly; extreme height clamped.
    let mut session = blank_session();
    let html = format!(
        "<!--StartFragment--><table><tr><td>Outer<table><tr><td>Inner</td></tr></table>Tail</td></tr></table>\
             <p><img src=\"DATA:IMAGE/PNG;base64,{tiny_b64}\" width=\"10\" height=\"999999999\"/>\
             <img src=\"data:image/png;base64,!!!corrupt!!!\"/>KeepText</p><!--EndFragment-->"
    );
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("nested table + case-insensitive data + corrupt img stripped");
    assert_eq!(session.store().body().index().tables().len(), 1);
    assert_eq!(session.store().body().index().drawings().len(), 1);
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
    )
    .expect("utf8");
    assert!(xml.contains("Outer"));
    assert!(xml.contains("Inner"));
    assert!(xml.contains("Tail"));
    assert!(xml.contains("KeepText"));

    // 2. OOXML fragment with duplicate <w:b/> in <w:rPr> and invalid <w:gridCol w:w="0"/> falls back cleanly.
    let mut ooxml_session = blank_session();
    let ooxml = format!(
        r#"<w:document xmlns:w="{}"><w:body>
              <w:p><w:r><w:rPr><w:b/><w:b/></w:rPr><w:t>DupBold</w:t></w:r></w:p>
              <w:tbl><w:tblGrid><w:gridCol w:w="0"/><w:gridCol w:w="999999"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr>
              </w:tbl>
            </w:body></w:document>"#,
        rocx_store::WML_NS
    );
    import_clipboard_payload(
        &mut ooxml_session,
        &ClipboardPayload {
            ooxml_fragment: Some(ooxml),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("dedup props and invalid gridCol fallback succeed");
    assert_eq!(body_para_text(&ooxml_session, 0), "DupBold");
    assert_eq!(ooxml_session.store().body().index().tables().len(), 1);

    // 3. Multi-byte UTF-8 crossing byte 4096 in HTML prefix scan works cleanly.
    let prefix = "é".repeat(2100); // 4200 bytes; byte 4096 lies inside a 2-byte UTF-8 sequence.
    let mut utf8_session = blank_session();
    import_clipboard_payload(
        &mut utf8_session,
        &ClipboardPayload {
            word_html: Some(format!("<p>{prefix}</p>")),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("multibyte boundary prefix scan");
    assert_eq!(body_para_text(&utf8_session, 0), prefix);
}

#[test]
fn html_table_colspan_63_with_trailing_cells_and_excess_rows_do_not_underflow() {
    let mut session = blank_session();
    let html = "<table><tr><td colspan=\"63\">First</td><td>Second</td><td>Third</td></tr></table>";
    import_clipboard_payload(
        &mut session,
        &ClipboardPayload {
            word_html: Some(html.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("colspan=63 + trailing cells must not panic or underflow");
    assert_eq!(session.store().body().index().tables().len(), 1);

    let mut many_rows = super::ClipTable::default();
    for _ in 0..(super::MAX_TABLE_ROWS + 5) {
        many_rows.rows.push(vec![super::ClipCell {
            colspan: 1,
            rowspan: 1,
            ..Default::default()
        }]);
    }
    let grid = super::compute_html_grid_layout(&many_rows);
    assert_eq!(grid.rows, super::MAX_TABLE_ROWS);
    assert_eq!(grid.placements.len(), super::MAX_TABLE_ROWS);
}

#[test]
fn original_mode_copy_and_cut_never_leak_hidden_insertions() {
    let ct = format!(
        r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
        rocx_store::OPC_CONTENT_TYPES_NS,
        rocx_store::CONTENT_TYPE_RELS,
        rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
        rocx_store::CONTENT_TYPE_STYLES,
        rocx_store::CONTENT_TYPE_SETTINGS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_OFFICE_DOCUMENT
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
        rocx_store::OPC_RELS_NS,
        rocx_store::REL_TYPE_STYLES,
        rocx_store::REL_TYPE_SETTINGS
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{}"><w:body><w:p>
              <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
              <w:ins w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:t xml:space="preserve">NEW </w:t></w:r></w:ins>
              <w:r><w:t>world</w:t></w:r>
            </w:p><w:sectPr/></w:body></w:document>"#,
        rocx_store::WML_NS
    );
    let bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        (
            "word/styles.xml".to_owned(),
            format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
        ),
        (
            "word/settings.xml".to_owned(),
            format!(
                r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
                rocx_store::WML_NS
            )
            .as_bytes(),
        ),
    ])
    .expect("zip");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).expect("pkg");
    let mut session = EditorSession::from_package(
        pkg,
        None,
        SessionConfig {
            markup_mode: rocx_contracts::MarkupViewMode::Original,
            ..SessionConfig::default()
        },
    )
    .expect("session");
    let p0 = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    let para = rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
    assert_eq!(session.project_paragraph_text(para), "Hello world");

    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 11,
                },
            )
            .expect("selection"),
        )
        .expect("set selection");

    // 1. Copy in Original mode must export only "Hello world" (never hidden "NEW ").
    let copied = export_selection_to_clipboard(&session).expect("copy in Original");
    assert_eq!(copied.plain_text.as_deref(), Some("Hello world"));
    assert!(
        !copied.word_html.as_deref().unwrap_or("").contains("NEW"),
        "wordHtml leaked hidden insertion: {:?}",
        copied.word_html
    );
    assert!(
        !copied
            .ooxml_fragment
            .as_deref()
            .unwrap_or("")
            .contains("NEW"),
        "ooxmlFragment leaked hidden insertion: {:?}",
        copied.ooxml_fragment
    );

    // 2. Cut in Original mode exports "Hello world" and preserves hidden <w:ins>"NEW "</w:ins>.
    let cut_outcome = session
        .execute_command(crate::commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.cut").unwrap(),
            serde_json::json!({}),
        ))
        .expect("cut in Original");
    assert_eq!(cut_outcome.data["plainText"].as_str(), Some("Hello world"));
    assert!(
        !cut_outcome.data["wordHtml"]
            .as_str()
            .unwrap_or("")
            .contains("NEW")
    );
    assert_eq!(body_para_text(&session, 0), "NEW ");
}

#[test]
fn decode_bounded_base64_and_empty_or_collapsed_clipboard_edge_cases() {
    let ok =
        super::decode_bounded_base64_labeled("SGVs\n bG8=\r\n", 16, "test").expect("valid base64");
    assert_eq!(ok, b"Hello");

    assert!(matches!(
        super::decode_bounded_base64_labeled("!!!not-base64!!!", 64, "test"),
        Err(CommandError::BadRequest(_))
    ));
    assert!(matches!(
        super::decode_bounded_base64_labeled("QUJDREVGRw==", 3, "test"),
        Err(CommandError::PayloadTooLarge(_))
    ));

    let mut session = blank_session();
    let pid = body_para_ids(&session)[0];
    let part_id = session.package().main_part_id().clone();
    session
        .store_mut()
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: pid,
                offset: 0,
                text: "Sample".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_offset: 3,
            },
        ))
        .unwrap();
    let collapsed_copy = export_selection_to_clipboard(&session).expect("collapsed copy");
    assert_eq!(collapsed_copy.plain_text, None);

    let empty_payload = ClipboardPayload::default();
    let changed = super::import_clipboard_payload_changed(
        &mut session,
        &empty_payload,
        PasteMode::KeepSourceFormatting,
    )
    .expect("empty payload ok");
    assert!(!changed);
    assert_eq!(body_para_text(&session, 0), "Sample");
}

#[test]
fn html_entities_css_cf_fragment_and_plain_text_sanitization() {
    let mut s = blank_session();
    let bad_payload = ClipboardPayload {
        word_html: Some("<p>Bad &customEntity;</p>".to_owned()),
        ..Default::default()
    };
    assert!(matches!(
        import_clipboard_payload(&mut s, &bad_payload, PasteMode::KeepSourceFormatting),
        Err(CommandError::BadRequest(_))
    ));

    let bad_num = ClipboardPayload {
        word_html: Some("<p>&#x110000;</p>".to_owned()),
        ..Default::default()
    };
    assert!(matches!(
        import_clipboard_payload(&mut s, &bad_num, PasteMode::KeepSourceFormatting),
        Err(CommandError::BadRequest(_))
    ));

    let truncated_cf = "Version:0.9\r\n<!--StartFragment--><p style=\"color:#abc;font-size:12px;font-family:'Calibri';text-align:justify;background:url(x)\">\
             A&nbsp;B&#x2014;&#169;&hellip;&amp;&lt;&gt;&quot;&apos;</p><style>.x{}</style>";
    import_clipboard_payload(
        &mut s,
        &ClipboardPayload {
            word_html: Some(truncated_cf.to_owned()),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("truncated cf html");
    let all_text = body_para_ids(&s)
        .iter()
        .enumerate()
        .map(|(i, _)| body_para_text(&s, i))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_text.contains("A\u{00A0}B\u{2014}\u{00A9}\u{2026}&<>\"'"));

    let mut plain_dst = blank_session();
    import_clipboard_payload(
        &mut plain_dst,
        &ClipboardPayload {
            plain_text: Some("Line1\r\n\tTabbed\x00Clean\rLine3".to_owned()),
            ..Default::default()
        },
        PasteMode::KeepTextOnly,
    )
    .expect("plain text sanitize");
    assert_eq!(body_para_ids(&plain_dst).len(), 3);
    assert_eq!(body_para_text(&plain_dst, 0), "Line1");
    assert!(body_para_text(&plain_dst, 1).contains("TabbedClean"));
    assert_eq!(body_para_text(&plain_dst, 2), "Line3");
}

#[test]
fn corrupt_png_malformed_ooxml_and_clear_table_cells_preserve_invariants() {
    let mut session = blank_session();
    let pid = body_para_ids(&session)[0];
    session
        .store_mut()
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: pid,
                offset: 0,
                text: "Untouched".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    assert!(
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                png_bytes: Some(vec![1, 2, 3, 4]),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .is_err()
    );
    assert_eq!(body_para_text(&session, 0), "Untouched");

    assert!(
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                ooxml_fragment: Some("<unclosed><w:p>".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .is_err()
    );
    assert_eq!(body_para_text(&session, 0), "Untouched");

    // Build 2x2 table via HTML paste, then clear its cells with clear_table_cells_contents.
    let mut tbl_session = blank_session();
    import_clipboard_payload(
        &mut tbl_session,
        &ClipboardPayload {
            word_html: Some(
                "<table><tr><td>C1</td><td>C2</td></tr><tr><td>C3</td><td>C4</td></tr></table>"
                    .to_owned(),
            ),
            ..Default::default()
        },
        PasteMode::KeepSourceFormatting,
    )
    .expect("html table");
    let tbl_elem = tbl_session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml("tbl"))
        })
        .expect("table");
    let mut tc_ids = Vec::new();
    for tr_n in &tbl_elem.children {
        if let Some(tr) = tr_n.as_element().filter(|e| e.is_wml("tr")) {
            for tc_n in &tr.children {
                if let Some(tc) = tc_n.as_element().filter(|e| e.is_wml("tc")) {
                    tc_ids.push(tc.id);
                }
            }
        }
    }
    assert_eq!(tc_ids.len(), 4);
    super::clear_table_cells_contents(&mut tbl_session, &StoryScope::Body, &tc_ids)
        .expect("clear cells");
}
