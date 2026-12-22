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
                    super::ClipInline::Image(Box::new(super::ClipImage {
                        bytes: TINY_PNG_BYTES.to_vec(),
                        content_type: "image/png".to_owned(),
                        width_emu: 914_400,
                        height_emu: 914_400,
                        name: "Tmp".to_owned(),
                        alt_text: None,
                        props: super::ClipImageProps::default(),
                    })),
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

mod image_props_roundtrip;
mod ooxml_word_html;
mod original_mode_copy;
