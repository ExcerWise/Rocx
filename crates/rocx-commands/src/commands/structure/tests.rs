use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    NoteKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS,
    write_zip_deterministic,
};
use serde_json::json;

use crate::commands::{CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

fn cmd(name: &str) -> CommandId {
    CommandId::new(name).expect("valid cmd")
}

fn exec(
    s: &mut EditorSession,
    name: &str,
    params: serde_json::Value,
) -> Result<CommandOutcome, CommandError> {
    s.execute_command(CommandRequest::new(cmd(name), params))
}

fn blank_session() -> EditorSession {
    EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
        .expect("blank")
}

fn png_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let crc = png_crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn make_png_header_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 2;
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    );
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn read_extent_emu(s: &EditorSession, drawing_id: u64) -> (i64, i64) {
    let drw = rocx_store::ops::find_element_in_part(
        s.package().main_part(),
        rocx_contracts::NodeId(drawing_id),
    )
    .expect("drawing exists");
    let mut stack = vec![drw];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "extent" {
            let cx = el
                .attr(&rocx_store::XmlNamespace::None, "cx")
                .and_then(|v| v.parse::<i64>().ok())
                .expect("cx attribute");
            let cy = el
                .attr(&rocx_store::XmlNamespace::None, "cy")
                .and_then(|v| v.parse::<i64>().ok())
                .expect("cy attribute");
            return (cx, cy);
        }
        for ch in &el.children {
            if let OoxmlNode::Element(ce) = ch {
                stack.push(ce);
            }
        }
    }
    panic!("missing extent element in drawing");
}

fn drawing_part_xml(s: &EditorSession) -> String {
    String::from_utf8(
        rocx_store::serialize_ooxml_part(s.package().main_part()).expect("serialize main part"),
    )
    .expect("utf8 xml")
}

fn verify_table_row_height_roundtrip_and_undo(s: &mut EditorSession) {
    exec(s, "table.insert", json!({ "rows": 2, "cols": 2 })).unwrap();
    exec(
        s,
        "table.rowHeight",
        json!({ "heightTwips": 720, "rule": "exact" }),
    )
    .unwrap();
    let xml_exact =
        String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
            .unwrap();
    assert!(
        xml_exact.contains(r#"<w:trHeight w:val="720" w:hRule="exact"/>"#),
        "{xml_exact}"
    );

    exec(
        s,
        "table.rowHeight",
        json!({ "heightTwips": 900, "rule": "atLeast" }),
    )
    .unwrap();
    let xml_at_least =
        String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
            .unwrap();
    assert!(
        xml_at_least.contains(r#"<w:trHeight w:val="900" w:hRule="atLeast"/>"#),
        "{xml_at_least}"
    );

    exec(
        s,
        "table.rowHeight",
        json!({ "heightPt": 24.0, "rule": "auto" }),
    )
    .unwrap();
    let xml_auto =
        String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
            .unwrap();
    assert!(
        xml_auto.contains(r#"<w:trHeight w:val="480" w:hRule="auto"/>"#),
        "{xml_auto}"
    );
    assert!(exec(s, "table.rowHeight", json!({})).is_err());
    assert!(
        exec(
            s,
            "table.rowHeight",
            json!({ "heightTwips": 720, "heightPt": 36.0 })
        )
        .is_err()
    );
    assert!(exec(s, "table.rowHeight", json!({ "rule": "bogus" })).is_err());
    for bad_twips in [-1, 31_681] {
        let err = exec(
            s,
            "table.rowHeight",
            json!({ "heightTwips": bad_twips, "rule": "exact" }),
        )
        .expect_err("out-of-range heightTwips must return BadRequest");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }

    exec(
        s,
        "table.rowHeight",
        json!({ "heightTwips": null, "rule": null }),
    )
    .unwrap();
    let xml_cleared =
        String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
            .unwrap();
    assert!(!xml_cleared.contains("<w:trHeight"), "{xml_cleared}");

    exec(s, "edit.undo", json!({})).unwrap();
    let xml_undone =
        String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
            .unwrap();
    assert!(xml_undone.contains(r#"w:val="480""#), "{xml_undone}");
}

fn verify_edit_move_range_atomic_undo_redo(edit_s: &mut EditorSession) {
    exec(edit_s, "edit.insertText", json!({ "text": "Hello Bold" })).unwrap();
    exec(edit_s, "edit.splitParagraph", json!({})).unwrap();
    exec(edit_s, "edit.insertText", json!({ "text": "Target: " })).unwrap();

    let body_paras = crate::commands::collect_story_paragraphs(edit_s.package().main_part());
    assert_eq!(body_paras.len(), 2);
    let p0 = body_paras[0];
    let p1 = body_paras[1];
    let part_id = edit_s.package().main_part_id().clone();
    edit_s
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
    exec(edit_s, "text.bold", json!({ "value": true })).unwrap();

    let overlap_err = exec(
        edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 6,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 10,
            "targetParagraphId": p0.0,
            "targetOffset": 8,
            "copy": false
        }),
    )
    .expect_err("self-overlap must be rejected");
    assert_eq!(
        overlap_err.control_error_code(),
        ControlErrorCode::BadRequest
    );

    let move_res = exec(
        edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 6,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 10,
            "targetParagraphId": p1.0,
            "targetOffset": 8,
            "copy": false
        }),
    )
    .unwrap();
    assert!(move_res.changed);
    let p0_el = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
    let p1_el = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(p0_el), "Hello ");
    assert_eq!(
        rocx_store::project_final_paragraph_text(p1_el),
        "Target: Bold"
    );
    let p1_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(edit_s.package().main_part()).unwrap())
            .unwrap();
    assert!(
        p1_xml.contains("<w:b/>"),
        "bold run formatting must be preserved: {p1_xml}"
    );

    exec(edit_s, "edit.undo", json!({})).unwrap();
    let p0_undo = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
    let p1_undo = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(p0_undo),
        "Hello Bold"
    );
    assert_eq!(
        rocx_store::project_final_paragraph_text(p1_undo),
        "Target: "
    );

    exec(edit_s, "edit.redo", json!({})).unwrap();
    let p0_redo = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
    let p1_redo = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
    assert_eq!(rocx_store::project_final_paragraph_text(p0_redo), "Hello ");
    assert_eq!(
        rocx_store::project_final_paragraph_text(p1_redo),
        "Target: Bold"
    );

    let copy_res = exec(
        edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p1.0,
            "sourceStartOffset": 8,
            "sourceEndParagraphId": p1.0,
            "sourceEndOffset": 12,
            "targetParagraphId": p0.0,
            "targetOffset": 6,
            "copy": true
        }),
    )
    .unwrap();
    assert!(copy_res.changed);
    let p0_copy = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
    let p1_copy = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(p0_copy),
        "Hello Bold"
    );
    assert_eq!(
        rocx_store::project_final_paragraph_text(p1_copy),
        "Target: Bold"
    );

    exec(
        edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 6,
            "targetParagraphId": p0.0,
            "targetOffset": 10,
            "copy": false
        }),
    )
    .unwrap();
    let p0_fwd = rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(p0_fwd),
        "BoldHello "
    );
    exec(edit_s, "edit.undo", json!({})).unwrap();
    assert!(
        exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 999,
                "targetParagraphId": p1.0,
                "targetOffset": 0
            })
        )
        .is_err()
    );
    assert!(
        exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "targetParagraphId": p1.0,
                "targetOffset": 0
            })
        )
        .is_err()
    );
}

fn assert_hf_navigation_and_slots(session: &mut EditorSession) {
    use crate::slots::{execute_slot, slot_state};

    exec(
        session,
        "insert.headerFooter",
        json!({ "action": "goToFooter" }),
    )
    .unwrap();
    let st_ftr = exec(session, "headerFooter.state", json!({})).unwrap();
    assert_eq!(st_ftr.data["activeKind"], "footer");
    assert_eq!(st_ftr.data["sectionIndex"], 0);

    exec(
        session,
        "insert.headerFooter",
        json!({ "action": "nextSection" }),
    )
    .unwrap();
    let st_sec1 = exec(session, "headerFooter.state", json!({})).unwrap();
    assert_eq!(st_sec1.data["activeKind"], "footer");
    assert_eq!(st_sec1.data["sectionIndex"], 1);
    assert!(slot_state(session, "headerFooter.linkToPrevious").active);

    exec(
        session,
        "insert.headerFooter",
        json!({ "action": "prevSection" }),
    )
    .unwrap();
    assert_eq!(
        exec(session, "headerFooter.state", json!({})).unwrap().data["sectionIndex"],
        0
    );

    exec(
        session,
        "insert.headerFooter",
        json!({ "action": "goToHeader" }),
    )
    .unwrap();
    assert_eq!(
        exec(session, "headerFooter.state", json!({})).unwrap().data["activeKind"],
        "header"
    );

    execute_slot(session, "headerFooter.headerDistance", Some(json!(600))).unwrap();
    execute_slot(session, "headerFooter.footerDistance", Some(json!(780))).unwrap();
    let st_step = exec(session, "headerFooter.state", json!({ "sectionIndex": 0 })).unwrap();
    assert_eq!(st_step.data["headerDistanceTwips"], 600);
    assert_eq!(st_step.data["footerDistanceTwips"], 780);
    assert!(!slot_state(session, "headerFooter.goToHeader").enabled);
    assert!(slot_state(session, "headerFooter.goToFooter").enabled);
    assert!(!slot_state(session, "headerFooter.prevSection").enabled);
    assert!(slot_state(session, "headerFooter.nextSection").enabled);
    assert!(!slot_state(session, "headerFooter.linkToPrevious").enabled);

    exec(
        session,
        "insert.headerFooter",
        json!({ "action": "nextSection" }),
    )
    .unwrap();
    assert!(slot_state(session, "headerFooter.linkToPrevious").enabled);
    assert!(slot_state(session, "headerFooter.linkToPrevious").active);
    execute_slot(session, "headerFooter.linkToPrevious", None).unwrap();
    assert!(!slot_state(session, "headerFooter.linkToPrevious").active);
    execute_slot(session, "headerFooter.linkToPrevious", None).unwrap();
    assert!(slot_state(session, "headerFooter.linkToPrevious").active);
}

fn new_normal_session() -> EditorSession {
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

fn extract_sdt_content_paragraph_texts(
    part: &rocx_store::OoxmlPart,
    sdt_id: rocx_contracts::NodeId,
) -> Vec<String> {
    let sdt = rocx_store::ops::find_element_in_part(part, sdt_id).expect("sdt element");
    let content = sdt
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|e| e.kind == rocx_store::NodeKind::ContentControlContent || e.is_wml("sdtContent"))
        .expect("sdtContent");
    content
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        .map(|e| rocx_store::project_final_paragraph_text(e))
        .collect()
}

fn extract_layout_tof_title_glyph_counts(layout: &rocx_layout::DocumentLayout) -> Vec<usize> {
    let mut out = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for item in col.blocks.iter() {
                if let rocx_layout::BlockBox::Paragraph(p) = item
                    && p.lines.first().is_some_and(|l| {
                        !l.runs.is_empty()
                            && l.runs
                                .iter()
                                .all(|r| r.kind == rocx_layout::PositionedRunKind::FieldResult)
                            && l.spacers.iter().any(|s| {
                                matches!(s.kind, rocx_layout::model::InlineSpacerKind::Tab)
                            })
                    })
                {
                    let title_glyphs = p
                        .lines
                        .first()
                        .and_then(|l| l.runs.first())
                        .map_or(0, |r| r.glyphs.len());
                    out.push(title_glyphs);
                }
            }
        }
    }
    out
}

fn temp_master_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir =
        std::env::temp_dir().join(format!("rocx_m17_t10_{tag}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let s = dir.to_string_lossy();
    std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn write_chapter_docx(path: &std::path::Path, text: &str) {
    let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": text })).unwrap();
    let bytes = s.package().to_bytes().unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn write_master_with_subdoc_docx(path: &std::path::Path, text: &str, target: &str) {
    let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": text })).unwrap();
    s.apply_lifecycle_op(
        &rocx_store::LifecycleOp::InsertSubDocument {
            insert_after_block_id: None,
            target_path: target.to_owned(),
        },
        rocx_store::TransactionOptions::interactive(),
    )
    .unwrap();
    let bytes = s.package().to_bytes().unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn assert_aggregate_payload_cap(dir: &std::path::Path) {
    let big_path = dir.join("big.docx");
    let mut big = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    let mut seed = 0x1234_5678_9abc_def0_u64;
    let mut buf = String::with_capacity(1_150_000);
    for _ in 0..(1_150_000 / 8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        for shift in [0, 8, 16, 24, 32, 40, 48, 56] {
            let ch = (b'A' + (((seed >> shift) as u8) % 26)) as char;
            buf.push(ch);
        }
    }
    exec(&mut big, "edit.insertText", json!({ "text": buf })).unwrap();
    std::fs::write(&big_path, big.package().to_bytes().unwrap()).unwrap();

    let sandbox = crate::PathSandbox::confined(vec![dir.to_path_buf()], vec![dir.to_path_buf()]);
    let mut sess = EditorSession::new_blank(crate::SessionConfig {
        sandbox,
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut sess,
        "file.saveAs",
        json!({ "path": dir.join("cap_master.docx").to_string_lossy() }),
    )
    .unwrap();
    for _ in 0..60 {
        exec(
            &mut sess,
            "master.insertSubDocument",
            json!({ "targetPath": "big.docx" }),
        )
        .unwrap();
    }
    let err = exec(&mut sess, "master.compileBook", json!({})).unwrap_err();
    assert!(matches!(
        err,
        crate::error::CommandError::PayloadTooLarge(_)
    ));
}

fn make_test_noisy_png(w: u32, h: u32, seed: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFF_u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(tag);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((h * (1 + w * 4)) as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let r = ((x.wrapping_mul(37 + seed) ^ y.wrapping_mul(73)) & 0xFF) as u8;
            let g = ((x.wrapping_mul(19) + y.wrapping_mul(59 + seed)) & 0xFF) as u8;
            raw.extend_from_slice(&[r, g, r ^ g, 255]);
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (idx, ch) in chunks.iter().enumerate() {
        zlib.push(u8::from(idx + 1 == chunks.len()));
        let len = ch.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(ch);
    }
    let (mut s1, mut s2) = (1_u32, 0_u32);
    for &b in &raw {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

fn find_layout_drawing_effects(
    layout: &rocx_layout::DocumentLayout,
    drawing_id: u64,
) -> Option<rocx_contracts::ImageEffectsSpec> {
    use rocx_layout::{BlockBox, InlineSpacerKind};

    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for block in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = block {
                    for line in p.lines.iter() {
                        for sp in line.spacers.iter() {
                            if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind
                                && db.node_id.0 == drawing_id
                            {
                                return db.image_effects.as_deref().copied();
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn verify_effects_round_trip(session: &mut EditorSession, d1: u64) {
    use rocx_contracts::ImageColorMode;

    exec(
        session,
        "image.effects",
        json!({
            "drawingId": d1,
            "colorMode": "sepia",
            "brightness": 15,
            "contrast": -10,
            "saturation": 25,
            "gamma": 1.5,
            "redOffset": 10,
            "greenOffset": -5,
            "blueOffset": 0,
        }),
    )
    .expect("image.effects");
    let layout = session.ensure_layout().expect("layout after effects");
    let fx = find_layout_drawing_effects(layout, d1).expect("DrawingBox::image_effects Some");
    assert_eq!(fx.color_mode, ImageColorMode::Sepia);
    assert_eq!(fx.brightness, 15);
    assert_eq!(fx.contrast, -10);
    assert_eq!(fx.saturation, 25);
    assert!((fx.gamma - 1.5).abs() < 1e-5);
    assert_eq!(fx.red_offset, 10);
    assert_eq!(fx.green_offset, -5);

    exec(
        session,
        "image.effects",
        json!({ "drawingId": d1, "reset": true }),
    )
    .expect("reset image.effects");
    let layout_reset = session.ensure_layout().expect("layout after reset");
    assert!(find_layout_drawing_effects(layout_reset, d1).is_none());
}

fn test_drawing_xml(id: u32, rid: &str) -> String {
    format!(
        r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    )
}

fn verify_sdt_and_tracked_skip(png_big: &[u8]) {
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset, PartId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES,
        WML_NS, XmlNamespace, write_zip_deterministic,
    };

    use crate::{ImageCompressPlanOptions, preview_image_compression};

    let r_ns = XmlNamespace::Rels.as_str();
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/><Relationship Id="rIdImg3" Type="{REL_TYPE_IMAGE}" Target="media/img3.png"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r>{}</w:r></w:p></w:sdtContent></w:sdt>
                <w:p><w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r>{}</w:r></w:ins></w:p>
                <w:sectPr/>
            </w:body></w:document>"#,
        test_drawing_xml(1, "rIdImg1"),
        test_drawing_xml(2, "rIdImg2"),
        test_drawing_xml(3, "rIdImg3"),
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/media/img1.png".to_owned(), png_big),
        ("word/media/img2.png".to_owned(), png_big),
        ("word/media/img3.png".to_owned(), png_big),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let opts_all = ImageCompressPlanOptions {
        preset: ImageCompressionPreset::Email96,
        custom_ppi: None,
        jpeg_quality: 75,
        jxl_quality: None,
        format: ImageCompressionFormat::Jpeg,
        delete_cropped_areas: false,
        apply_to_all: true,
    };
    assert_eq!(
        preview_image_compression(&session, opts_all)
            .unwrap()
            .target_count,
        1
    );

    let out = exec(
        &mut session,
        "image.compress",
        json!({ "preset": "email96", "jpegQuality": 75, "format": "jpeg", "applyToAll": true }),
    )
    .expect("applyToAll compresses only editable image");
    assert!(out.changed);
    assert_eq!(out.data["compressedCount"].as_u64(), Some(1));
    assert_eq!(
        session
            .package()
            .raw_part(&PartId::new("word/media/img2.png").unwrap()),
        Some(png_big)
    );
    assert_eq!(
        session
            .package()
            .raw_part(&PartId::new("word/media/img3.png").unwrap()),
        Some(png_big)
    );
}

fn verify_forms_protection_skip(png_big: &[u8]) {
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset, PartId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HEADER,
        REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        XmlNamespace, write_zip_deterministic,
    };

    use crate::{ImageCompressPlanOptions, preview_image_compression};

    let r_ns = XmlNamespace::Rels.as_str();
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/><w:headerReference w:type="default" r:id="rIdHdr"/></w:sectPr>
            </w:body></w:document>"#,
        test_drawing_xml(1, "rIdImg1"),
        test_drawing_xml(2, "rIdImg2"),
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
        test_drawing_xml(3, "rIdHImg"),
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/header1.xml.rels".to_owned(),
            hdr_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/media/img1.png".to_owned(), png_big),
        ("word/media/img2.png".to_owned(), png_big),
        ("word/media/hdr.png".to_owned(), png_big),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let opts_all = ImageCompressPlanOptions {
        preset: ImageCompressionPreset::Email96,
        custom_ppi: None,
        jpeg_quality: 75,
        jxl_quality: None,
        format: ImageCompressionFormat::Jpeg,
        delete_cropped_areas: false,
        apply_to_all: true,
    };
    assert_eq!(
        preview_image_compression(&session, opts_all)
            .unwrap()
            .target_count,
        1
    );

    let out = exec(
        &mut session,
        "image.compress",
        json!({ "preset": "email96", "jpegQuality": 75, "format": "jpeg", "applyToAll": true }),
    )
    .expect("forms applyToAll compresses only open section");
    assert!(out.changed);
    assert_eq!(out.data["compressedCount"].as_u64(), Some(1));
    assert_eq!(
        session
            .package()
            .raw_part(&PartId::new("word/media/img1.png").unwrap()),
        Some(png_big)
    );
    assert_eq!(
        session
            .package()
            .raw_part(&PartId::new("word/media/hdr.png").unwrap()),
        Some(png_big)
    );
}

fn count_dark_pixels_in_tile(tile: &rocx_render::RgbaTile) -> usize {
    tile.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 200 && px[0] < 80 && px[1] < 80 && px[2] < 80)
        .count()
}

struct MasterTestDirGuard(std::path::PathBuf);

impl MasterTestDirGuard {
    fn new(tag: &str) -> Self {
        Self(temp_master_dir(tag))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for MasterTestDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ReadOnlyFixture(std::path::PathBuf, std::fs::Permissions);

impl ReadOnlyFixture {
    fn new(path: &std::path::Path) -> Self {
        let original = std::fs::metadata(path).unwrap().permissions();
        let mut perms = original.clone();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms).unwrap();
        Self(path.to_owned(), original)
    }
}

impl Drop for ReadOnlyFixture {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, self.1.clone());
    }
}

fn new_confined_master_session(dir: &std::path::Path) -> EditorSession {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("template pkg");
    EditorSession::from_package(
        pkg,
        None,
        crate::SessionConfig {
            sandbox: crate::PathSandbox::confined(vec![dir.to_path_buf()], vec![dir.to_path_buf()]),
            ..crate::SessionConfig::default()
        },
    )
    .expect("confined master session")
}

fn write_headed_chapter_docx(path: &std::path::Path, heading: &str, body_paragraphs: &[&str]) {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("chapter template pkg");
    let mut s = EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": heading })).unwrap();
    exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).unwrap();
    for body_text in body_paragraphs {
        exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut s, "style.apply", json!({ "styleId": "Normal" })).unwrap();
        exec(&mut s, "edit.insertText", json!({ "text": body_text })).unwrap();
    }
    let bytes = s.package().to_bytes().unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn read_docx_all_text(path: &std::path::Path) -> String {
    let bytes = std::fs::read(path).expect("read docx");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::default()).expect("parse docx");
    let mut out = String::new();
    for p in pkg.main_part().root.children.iter() {
        fn walk_text(n: &OoxmlNode, buf: &mut String) {
            match n {
                OoxmlNode::Text(t) => buf.push_str(&t.value),
                OoxmlNode::Element(e) => {
                    if e.kind == rocx_store::NodeKind::Paragraph {
                        let s = rocx_store::project_final_paragraph_text(e);
                        if !s.is_empty() {
                            if !buf.is_empty() {
                                buf.push('\n');
                            }
                            buf.push_str(&s);
                        }
                        return;
                    }
                    for c in &e.children {
                        walk_text(c, buf);
                    }
                }
            }
        }
        walk_text(p, &mut out);
    }
    out
}

fn move_caret_to_para(
    session: &mut EditorSession,
    para_id: rocx_contracts::NodeId,
    utf16_offset: u32,
) {
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: para_id,
                utf16_offset,
            },
        ))
        .expect("set selection");
}

fn build_custom_dotx_bytes(
    theme_id: &str,
    heading_color: &str,
    extra_style_id: &str,
    pg_w_twips: i32,
    pg_h_twips: i32,
) -> Vec<u8> {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("base template pkg");
    let mut s = EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
    exec(&mut s, "design.applyTheme", json!({ "theme": theme_id })).unwrap();
    exec(
        &mut s,
        "style.modify",
        json!({
            "styleId": "Heading1",
            "rPr": [{ "local_name": "color", "attributes": { "val": heading_color } }]
        }),
    )
    .unwrap();
    exec(
        &mut s,
        "style.create",
        json!({
            "styleId": extra_style_id,
            "name": extra_style_id,
            "kind": "paragraph",
            "rPr": [{ "local_name": "color", "attributes": { "val": heading_color } }]
        }),
    )
    .unwrap();
    exec(
        &mut s,
        "section.pageSetupExtended",
        json!({
            "pageWidthTwips": pg_w_twips,
            "pageHeightTwips": pg_h_twips
        }),
    )
    .unwrap();
    let dotx = rocx_store::convert_to_template(s.package()).expect("convert to dotx");
    dotx.to_bytes().expect("serialize dotx")
}

fn style_color_val(pkg: &OoxmlPackage, style_id: &str) -> Option<String> {
    rocx_store::get_style(pkg, style_id).and_then(|def| {
        def.r_pr.into_iter().find_map(|prop| {
            (prop.local_name == "color")
                .then(|| prop.attributes.get("val").cloned())
                .flatten()
        })
    })
}

fn package_settings_has_child(pkg: &OoxmlPackage, local_name: &str) -> bool {
    let Some(settings_id) = pkg
        .relationships()
        .for_owner(Some(pkg.main_part_id()))
        .iter()
        .find(|r| r.rel_type == rocx_store::REL_TYPE_SETTINGS)
        .and_then(|r| {
            rocx_contracts::PartId::new(format!("word/{}", r.raw_target.trim_start_matches('/')))
                .ok()
        })
    else {
        return false;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return false;
    };
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.local_name.as_ref() == local_name)
}

fn package_pg_sz(pkg: &OoxmlPackage) -> Option<(String, String)> {
    let body = super::super::outline::find_body_element(pkg)?;
    let sect = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))?;
    let pg_sz = sect
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pgSz"))?;
    Some((
        pg_sz.wml_attr("w")?.to_owned(),
        pg_sz.wml_attr("h")?.to_owned(),
    ))
}

mod caption_tof_cross;
mod chart_commands_mutate;
mod citation_switch_tag;
mod issue14_barcode_renders;
mod master_compile_book;
mod master_doc_split;
mod picture_watermark_scale;
mod shape_linked_textbox;
mod table_commands_row;
mod tc_xe_fields;
mod zotero_commands;
