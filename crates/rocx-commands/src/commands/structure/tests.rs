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

#[test]
fn table_commands_cover_insert_row_col_merge_split_styling_and_errors() {
    let mut s = blank_session();
    assert!(exec(&mut s, "table.insert", json!({ "rows": 0, "cols": 2 })).is_err());
    assert!(exec(&mut s, "table.insert", json!({ "rows": 2, "cols": 64 })).is_err());
    assert!(exec(&mut s, "table.insertRow", json!({})).is_err());
    assert!(exec(&mut s, "table.mergeCells", json!({})).is_err());

    let tbl = exec(
        &mut s,
        "table.insert",
        json!({ "rows": 2, "cols": 2, "columnWidthsTwips": [2400, 2400] }),
    )
    .expect("table insert");
    let tbl_id = tbl.data["tableId"].as_u64().unwrap();
    let part_id = s.package().main_part_id().clone();
    let tbl_elem = rocx_store::ops::find_element_in_part(
        s.package().main_part(),
        rocx_contracts::NodeId(tbl_id),
    )
    .unwrap();
    let mut tc_ids = Vec::new();
    let first_p = super::first_paragraph_inside(tbl_elem).unwrap();
    super::collect_table_cell_ids(tbl_elem, &mut tc_ids);
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id,
            paragraph_id: first_p,
            utf16_offset: 0,
        },
    ))
    .unwrap();

    exec(&mut s, "table.insertRow", json!({ "after": true })).unwrap();
    exec(
        &mut s,
        "table.insertColumn",
        json!({ "after": true, "widthTwips": 1440 }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.columnWidths",
        json!({ "widthsTwips": [1800, 1800, 1440] }),
    )
    .unwrap();
    exec(&mut s, "table.cellFill", json!({ "fillHex": "DDEBF7" })).unwrap();
    exec(&mut s, "table.cellFill", json!({ "fillHex": "clear" })).unwrap();
    exec(&mut s, "table.cellAlign", json!({ "align": "center" })).unwrap();
    assert!(exec(&mut s, "table.cellAlign", json!({ "align": "diagonal" })).is_err());
    exec(
            &mut s,
            "table.cellBorders",
            json!({ "borders": [{ "edge": "top", "val": "single", "sizeEighthsPt": 8, "color": "112233" }] }),
        )
        .unwrap();
    exec(
        &mut s,
        "table.properties",
        json!({ "alignment": "center", "widthTwips": 5040, "headerRowCount": 1 }),
    )
    .unwrap();
    assert!(exec(&mut s, "table.properties", json!({ "alignment": "middle" })).is_err());
    let tbl_elem_now = rocx_store::ops::find_element_in_part(
        s.package().main_part(),
        rocx_contracts::NodeId(tbl_id),
    )
    .unwrap();
    let mut live_tcs = Vec::new();
    super::collect_table_cell_ids(tbl_elem_now, &mut live_tcs);
    exec(
        &mut s,
        "table.mergeCells",
        json!({ "cellIds": [live_tcs[0], live_tcs[1]] }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.splitCell",
        json!({ "cellId": live_tcs[0].0, "rows": 1, "cols": 2 }),
    )
    .unwrap();
    assert!(
        exec(
            &mut s,
            "table.splitCell",
            json!({ "cellId": live_tcs[0].0, "rows": 0, "cols": 2 })
        )
        .is_err()
    );
    let tbl_elem_after = rocx_store::ops::find_element_in_part(
        s.package().main_part(),
        rocx_contracts::NodeId(tbl_id),
    )
    .unwrap();
    let live_p = super::first_paragraph_inside(tbl_elem_after).unwrap();
    let part_id2 = s.package().main_part_id().clone();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id2,
            paragraph_id: live_p,
            utf16_offset: 0,
        },
    ))
    .unwrap();
    exec(&mut s, "table.deleteRow", json!({})).unwrap();
    exec(
        &mut s,
        "table.deleteColumn",
        json!({ "tableId": tbl_id, "colIndex": 0 }),
    )
    .unwrap();
}

#[test]
fn links_bookmarks_fields_equations_watermarks_headers_and_notes() {
    let mut s = blank_session();
    exec(
        &mut s,
        "edit.insertText",
        json!({ "text": "Hello link world" }),
    )
    .unwrap();
    assert_eq!(
        exec(
            &mut s,
            "insert.hyperlink",
            json!({ "url": "javascript:alert(1)", "start": 0, "end": 5 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );
    exec(
        &mut s,
        "insert.hyperlink",
        json!({ "url": "https://example.org", "start": 6, "end": 10 }),
    )
    .unwrap();
    exec(&mut s, "insert.removeHyperlink", json!({})).unwrap();
    assert!(exec(&mut s, "insert.removeHyperlink", json!({})).is_err());

    exec(
        &mut s,
        "insert.bookmark",
        json!({ "name": "sec_one", "start": 0, "end": 4 }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.deleteBookmark",
        json!({ "name": "sec_one" }),
    )
    .unwrap();

    exec(&mut s, "insert.pageField", json!({ "kind": "page" })).unwrap();
    exec(&mut s, "insert.pageField", json!({ "kind": "numPages" })).unwrap();
    exec(
        &mut s,
        "insert.pageField",
        json!({ "kind": "sectionPages" }),
    )
    .unwrap();
    assert!(exec(&mut s, "insert.pageField", json!({ "kind": "unknown" })).is_err());

    assert!(exec(&mut s, "insert.equation", json!({})).is_err());
    let eq = exec(&mut s, "insert.equation", json!({ "linearText": "a+b=c" })).unwrap();
    let eq_id = eq.data["equationId"].as_u64().unwrap();
    exec(
        &mut s,
        "insert.removeEquation",
        json!({ "equationId": eq_id }),
    )
    .unwrap();

    exec(&mut s, "insert.toc", json!({})).unwrap();
    exec(&mut s, "insert.footnote", json!({ "text": "Foot" })).unwrap();
    exec(&mut s, "insert.endnote", json!({ "text": "End" })).unwrap();
    exec(
        &mut s,
        "insert.watermark",
        json!({ "kind": "text", "text": "DRAFT", "colorHex": "AA0000" }),
    )
    .unwrap();
    exec(&mut s, "insert.watermark", json!({ "kind": "none" })).unwrap();
    assert!(exec(&mut s, "insert.watermark", json!({ "kind": "bad" })).is_err());

    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "header", "type": "first" }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "setOptions", "differentFirstPage": true }),
    )
    .unwrap();
    assert!(exec(&mut s, "insert.headerFooter", json!({ "action": "bogus" })).is_err());

    // Notes story context disallows TOC and nested footnote insertion.
    let notes_scope = StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    };
    let notes_part = super::story_part(s.package(), &notes_scope).expect("footnotes part");
    let note_p = crate::commands::collect_story_paragraphs(notes_part)[0];
    s.set_selection(DocumentSelection::collapsed(
        notes_scope,
        CaretPosition {
            part_id: notes_part.part_id.clone(),
            paragraph_id: note_p,
            utf16_offset: 0,
        },
    ))
    .unwrap();
    assert!(!s.can_execute(&cmd("insert.toc")).enabled);
    assert!(!s.can_execute(&cmd("insert.footnote")).enabled);
    assert!(exec(&mut s, "insert.toc", json!({})).is_err());
    assert!(exec(&mut s, "insert.footnote", json!({ "text": "bad" })).is_err());
}

#[test]
fn sdt_legacy_forms_and_image_operations_cover_edge_cases() {
    let mut s = blank_session();
    assert!(!s.can_execute(&cmd("insert.setContentControlValue")).enabled);
    assert!(
        exec(
            &mut s,
            "insert.setContentControlValue",
            json!({ "value": "x" })
        )
        .is_err()
    );
    exec(&mut s, "edit.insertText", json!({ "text": "Field" })).unwrap();
    let sdt = exec(
        &mut s,
        "insert.contentControl",
        json!({ "kind": "checkbox", "checked": false, "inline": true, "alias": "Approve" }),
    )
    .unwrap();
    let sdt_id = sdt.data["sdtId"].as_u64().unwrap();
    exec(
        &mut s,
        "insert.setContentControlValue",
        json!({ "sdtId": sdt_id, "checked": true }),
    )
    .unwrap();

    assert!(!s.can_execute(&cmd("image.resize")).enabled);
    assert!(exec(&mut s, "image.insert", json!({ "bytesBase64": "!!!" })).is_err());
    let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytesBase64": TINY_PNG_B64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": { "mode": "square", "relativeFromH": "column", "offsetXEmu": 1000, "relativeFromV": "paragraph", "offsetYEmu": 2000 }
            }),
        )
        .unwrap();
    let did = img.data["drawingId"].as_u64().unwrap();
    exec(
        &mut s,
        "image.resize",
        json!({ "drawingId": did, "widthEmu": 1_828_800, "heightEmu": 914_400 }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.position",
        json!({ "drawingId": did, "relativeFromH": "page", "alignH": "center" }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.crop",
        json!({ "drawingId": did, "left": 5000, "top": 0, "right": 5000, "bottom": 0 }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.wrap",
        json!({ "drawingId": did, "mode": "tight", "wrapText": "largest" }),
    )
    .unwrap();
    assert!(
        exec(
            &mut s,
            "image.metadata",
            json!({ "drawingId": did, "hyperlink": "javascript:alert(1)" })
        )
        .is_err()
    );
    exec(
            &mut s,
            "image.metadata",
            json!({ "drawingId": did, "name": "Logo", "altText": "Alt", "hyperlink": "https://example.org" }),
        )
        .unwrap();
    exec(
        &mut s,
        "image.transform",
        json!({ "drawingId": did, "rotation60k": 5_400_000, "flipH": true }),
    )
    .unwrap();
    exec(&mut s, "image.delete", json!({ "drawingId": did })).unwrap();

    // Legacy form fields loaded from package XML.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:ddList><w:listEntry w:val="A"/><w:listEntry w:val="B"/></w:ddList></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:textInput><w:default w:val="hi"/></w:textInput></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let form_pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut form_s = EditorSession::from_package(form_pkg, None, SessionConfig::default()).unwrap();
    let mut fld_ids = Vec::new();
    fn collect_flds(el: &OoxmlElement, out: &mut Vec<u64>) {
        if el.is_wml("fldChar") && el.wml_attr("fldCharType") == Some("begin") {
            out.push(el.id.0);
        }
        for ch in &el.children {
            if let OoxmlNode::Element(ce) = ch {
                collect_flds(ce, out);
            }
        }
    }
    collect_flds(&form_s.package().main_part().root, &mut fld_ids);
    assert_eq!(fld_ids.len(), 3);
    exec(
        &mut form_s,
        "insert.legacyCheckbox",
        json!({ "fldCharId": fld_ids[0], "checked": true }),
    )
    .unwrap();
    exec(
        &mut form_s,
        "insert.legacyDropdown",
        json!({ "fldCharId": fld_ids[1], "selectedIndex": 1 }),
    )
    .unwrap();
    exec(
        &mut form_s,
        "insert.legacyTextDefault",
        json!({ "fldCharId": fld_ids[2], "defaultText": "Updated" }),
    )
    .unwrap();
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

#[test]
fn image_insert_uses_natural_proportions_and_fits_document_setup() {
    // (a) Small 200x100 PNG at 96 DPI -> 150pt x 75pt -> 1_905_000 x 952_500 EMU.
    let mut s = blank_session();
    let small = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(200, 100),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    let small_id = small.data["drawingId"].as_u64().unwrap();
    assert_eq!(small.data["widthEmu"].as_i64(), Some(1_905_000));
    assert_eq!(small.data["heightEmu"].as_i64(), Some(952_500));
    assert_eq!(read_extent_emu(&s, small_id), (1_905_000, 952_500));

    // (b) Wide 2400x1200 PNG fits US Letter portrait content width (468pt x 234pt).
    let wide = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(2400, 1200),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    assert_eq!(wide.data["widthEmu"].as_i64(), Some(5_943_600));
    assert_eq!(wide.data["heightEmu"].as_i64(), Some(2_971_800));

    // (c) Landscape with narrow 0.5" margins -> 720pt width x 540pt height -> 720pt x 360pt.
    exec(
        &mut s,
        "section.orientation",
        json!({ "orientation": "landscape" }),
    )
    .unwrap();
    exec(
        &mut s,
        "section.margins",
        json!({ "topTwips": 720, "rightTwips": 720, "bottomTwips": 720, "leftTwips": 720 }),
    )
    .unwrap();
    let landscape_wide = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(2400, 1200),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    assert_eq!(landscape_wide.data["widthEmu"].as_i64(), Some(9_144_000));
    assert_eq!(landscape_wide.data["heightEmu"].as_i64(), Some(4_572_000));

    // (d) Tall 600x2400 PNG clamps to US Letter portrait margin height (648pt -> 162pt x 648pt).
    let mut tall_s = blank_session();
    let tall = exec(
        &mut tall_s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(600, 2400),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    assert_eq!(tall.data["widthEmu"].as_i64(), Some(2_057_400));
    assert_eq!(tall.data["heightEmu"].as_i64(), Some(8_229_600));

    // (e) SVG preserves intrinsic 2:1 aspect ratio.
    let svg = exec(
            &mut tall_s,
            "image.insert",
            json!({
                "bytes": br#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="150"></svg>"#.to_vec(),
                "contentType": "image/svg+xml",
            }),
        )
        .unwrap();
    let svg_w = svg.data["widthEmu"].as_i64().unwrap();
    let svg_h = svg.data["heightEmu"].as_i64().unwrap();
    assert_eq!(svg_w, svg_h * 2);

    // (f) Explicit widthEmu alone preserves image aspect ratio.
    let partial = exec(
        &mut tall_s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(200, 100),
            "contentType": "image/png",
            "widthEmu": 1_000_000,
        }),
    )
    .unwrap();
    assert_eq!(partial.data["widthEmu"].as_i64(), Some(1_000_000));
    assert_eq!(partial.data["heightEmu"].as_i64(), Some(500_000));

    // (g) Unreadable stub bytes fall back to 1in x 1in square.
    let fallback = exec(
        &mut tall_s,
        "image.insert",
        json!({
            "bytes": b"stub-unreadable".to_vec(),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    assert_eq!(fallback.data["widthEmu"].as_i64(), Some(914_400));
    assert_eq!(fallback.data["heightEmu"].as_i64(), Some(914_400));
}

#[test]
fn image_opacity_sets_alpha_and_coalesces_history_group() {
    let mut s = blank_session();
    let img = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(100, 100),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    let did = img.data["drawingId"].as_u64().unwrap();

    exec(
        &mut s,
        "image.opacity",
        json!({ "drawingId": did, "opacityPct": 50.0, "historyGroup": 42 }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.opacity",
        json!({ "drawingId": did, "opacity1000": 75_000, "historyGroup": 42 }),
    )
    .unwrap();
    let xml = drawing_part_xml(&s);
    assert!(xml.contains(r#"amt="75000""#));

    // Both opacity updates in historyGroup 42 undo in a single step.
    exec(&mut s, "edit.undo", json!({})).unwrap();
    assert!(!drawing_part_xml(&s).contains("alphaModFix"));

    exec(
        &mut s,
        "image.opacity",
        json!({ "drawingId": did, "opacityPct": 40 }),
    )
    .unwrap();
    assert!(drawing_part_xml(&s).contains(r#"amt="40000""#));

    exec(
        &mut s,
        "image.opacity",
        json!({ "drawingId": did, "opacityPct": 100 }),
    )
    .unwrap();
    assert!(!drawing_part_xml(&s).contains("alphaModFix"));

    assert_eq!(
        exec(
            &mut s,
            "image.opacity",
            json!({ "drawingId": did, "opacityPct": 101 })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::BadRequest
    );
    assert_eq!(
        exec(&mut s, "image.opacity", json!({ "drawingId": did }))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::BadRequest
    );
}

#[test]
fn image_replace_updates_media_and_respects_preserve_size() {
    let mut s = blank_session();
    let img = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(200, 100),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    let did = img.data["drawingId"].as_u64().unwrap();
    exec(
        &mut s,
        "image.crop",
        json!({ "drawingId": did, "left": 10_000, "top": 0, "right": 10_000, "bottom": 0 }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.resize",
        json!({ "drawingId": did, "widthEmu": 3_810_000, "heightEmu": 1_905_000 }),
    )
    .unwrap();

    let replacement_bytes = make_png_header_bytes(400, 400);
    exec(
        &mut s,
        "image.replace",
        json!({
            "drawingId": did,
            "bytes": replacement_bytes,
            "contentType": "image/png",
            "preserveSize": false,
        }),
    )
    .unwrap();
    assert_eq!(read_extent_emu(&s, did), (3_810_000, 3_810_000));
    let xml_after = drawing_part_xml(&s);
    assert!(
        !xml_after.contains(r#"l="10000""#),
        "crop should be reset when preserveSize is false"
    );
    assert!(
        s.package()
            .raw_parts()
            .values()
            .any(|b| b == &replacement_bytes)
    );

    // Replacing with preserveSize: true keeps exact frame dimensions.
    let wide_bytes = make_png_header_bytes(200, 100);
    exec(
        &mut s,
        "image.replace",
        json!({
            "drawingId": did,
            "bytes": wide_bytes,
            "contentType": "image/png",
            "preserveSize": true,
        }),
    )
    .unwrap();
    assert_eq!(read_extent_emu(&s, did), (3_810_000, 3_810_000));

    // Confined sandbox rejects reading outside path.
    let allowed_dir = std::env::temp_dir().join("rocx_cmd_img_replace_allowed");
    let outside_dir = std::env::temp_dir().join("rocx_cmd_img_replace_outside");
    let _ = std::fs::create_dir_all(&allowed_dir);
    let _ = std::fs::create_dir_all(&outside_dir);
    let outside_img = outside_dir.join("outside.png");
    std::fs::write(&outside_img, &wide_bytes).unwrap();
    s.set_sandbox(crate::PathSandbox::confined(
        vec![allowed_dir.clone()],
        vec![],
    ));
    let err = exec(
        &mut s,
        "image.replace",
        json!({
            "drawingId": did,
            "path": outside_img.to_string_lossy(),
        }),
    )
    .expect_err("sandbox must block outside path");
    assert!(matches!(err, CommandError::SandboxViolation(_)));
    let _ = std::fs::remove_dir_all(&allowed_dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn image_wrap_supports_behind_text_and_clears_behind_doc() {
    let mut s = blank_session();
    let img = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(100, 100),
            "contentType": "image/png",
        }),
    )
    .unwrap();
    let did = img.data["drawingId"].as_u64().unwrap();

    exec(
        &mut s,
        "image.wrap",
        json!({ "drawingId": did, "mode": "behindText" }),
    )
    .unwrap();
    let xml_behind = drawing_part_xml(&s);
    assert!(xml_behind.contains("wrapNone"));
    assert!(xml_behind.contains(r#"behindDoc="1""#));

    exec(
        &mut s,
        "image.wrap",
        json!({ "drawingId": did, "mode": "inFrontOfText" }),
    )
    .unwrap();
    let xml_front = drawing_part_xml(&s);
    assert!(xml_front.contains("wrapNone"));
    assert!(xml_front.contains(r#"behindDoc="0""#));

    exec(
        &mut s,
        "image.wrap",
        json!({ "drawingId": did, "mode": "behindText" }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.wrap",
        json!({ "drawingId": did, "mode": "square" }),
    )
    .unwrap();
    let xml_square = drawing_part_xml(&s);
    assert!(xml_square.contains("wrapSquare"));
    assert!(xml_square.contains(r#"behindDoc="0""#));
}

#[test]
fn image_crop_supports_atomic_resize_and_position_with_single_undo() {
    let mut s = blank_session();
    let img = exec(
        &mut s,
        "image.insert",
        json!({
            "bytes": make_png_header_bytes(200, 100),
            "contentType": "image/png",
            "widthEmu": 1_270_000,
            "heightEmu": 762_000,
            "anchor": {
                "mode": "square",
                "relativeFromH": "page",
                "offsetXEmu": 1_270_000,
                "relativeFromV": "page",
                "offsetYEmu": 1_524_000,
            }
        }),
    )
    .unwrap();
    let did = img.data["drawingId"].as_u64().unwrap();

    // Providing widthEmu without heightEmu must be rejected as BadRequest.
    let bad = exec(
        &mut s,
        "image.crop",
        json!({
            "drawingId": did,
            "left": 25_000,
            "top": 0,
            "right": 0,
            "bottom": 0,
            "widthEmu": 952_500,
        }),
    )
    .expect_err("partial resize dimensions rejected");
    assert_eq!(bad.control_error_code(), ControlErrorCode::BadRequest);

    // Providing full crop + resize + position commits atomically and reverts in one undo.
    exec(
        &mut s,
        "image.crop",
        json!({
            "drawingId": did,
            "left": 25_000,
            "top": 0,
            "right": 0,
            "bottom": 0,
            "widthEmu": 952_500,
            "heightEmu": 762_000,
            "position": {
                "relativeFromH": "page",
                "offsetXEmu": 1_587_500,
                "relativeFromV": "page",
                "offsetYEmu": 1_524_000,
            }
        }),
    )
    .unwrap();
    assert_eq!(read_extent_emu(&s, did), (952_500, 762_000));
    let xml_cropped = drawing_part_xml(&s);
    assert!(xml_cropped.contains(r#"l="25000""#));
    assert!(xml_cropped.contains("<wp:posOffset>1587500</wp:posOffset>"));

    exec(&mut s, "edit.undo", json!({})).unwrap();
    assert_eq!(read_extent_emu(&s, did), (1_270_000, 762_000));
    let xml_undone = drawing_part_xml(&s);
    assert!(!xml_undone.contains(r#"l="25000""#));
    assert!(xml_undone.contains("<wp:posOffset>1270000</wp:posOffset>"));
}

#[test]
fn picture_watermark_respects_scale_pct_and_auto() {
    let png = make_png_header_bytes(100, 100);
    let extract_style = |scale: serde_json::Value| -> String {
        let mut s = blank_session();
        exec(
            &mut s,
            "insert.watermark",
            json!({
                "kind": "picture",
                "bytes": png,
                "contentType": "image/png",
                "washout": true,
                "scalePct": scale,
            }),
        )
        .expect("insert picture watermark");
        let hdr_id = rocx_contracts::PartId::new("word/header1.xml").unwrap();
        let hdr = s.package().part(&hdr_id).expect("header1.xml");
        String::from_utf8(rocx_store::serialize_ooxml_part(hdr).unwrap()).unwrap()
    };

    let xml_50 = extract_style(json!(50));
    let xml_200 = extract_style(json!(200));
    let xml_auto = extract_style(json!("auto"));

    assert!(
        xml_50.contains("width:234pt;height:234pt"),
        "50% must scale to 234pt: {xml_50}"
    );
    assert!(
        xml_200.contains("width:936pt;height:936pt"),
        "200% must scale to 936pt: {xml_200}"
    );
    assert!(
        xml_auto.contains("width:468pt;height:468pt"),
        "auto must keep 468pt: {xml_auto}"
    );
    assert_ne!(xml_50, xml_200);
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
        xml_exact.contains(r#"<w:trHeight w:hRule="exact" w:val="720"/>"#),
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
        xml_at_least.contains(r#"<w:trHeight w:hRule="atLeast" w:val="900"/>"#),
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
        xml_auto.contains(r#"<w:trHeight w:hRule="auto" w:val="480"/>"#),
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

#[test]
fn table_row_height_and_edit_move_range_atomic_undo_redo() {
    let mut s = blank_session();
    verify_table_row_height_roundtrip_and_undo(&mut s);

    let mut edit_s = blank_session();
    verify_edit_move_range_atomic_undo_redo(&mut edit_s);

    let body_paras = crate::commands::collect_story_paragraphs(edit_s.package().main_part());
    let p0 = body_paras[0];
    let p1 = body_paras[1];
    exec(
        &mut edit_s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    let move_prot_err = exec(
        &mut edit_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p0.0,
            "sourceStartOffset": 0,
            "sourceEndParagraphId": p0.0,
            "sourceEndOffset": 5,
            "targetParagraphId": p1.0,
            "targetOffset": 0,
            "copy": false
        }),
    )
    .expect_err("ReadOnly protection must reject edit.moveRange");
    assert!(matches!(
        move_prot_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    exec(
        &mut s,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    let row_prot_err = exec(
        &mut s,
        "table.rowHeight",
        json!({ "heightTwips": 600, "rule": "exact" }),
    )
    .expect_err("ReadOnly protection must reject table.rowHeight");
    assert!(matches!(
        row_prot_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
}

#[test]
fn m14_forms_protection_and_multiparagraph_target_end_roundtrip() {
    // 1. Multi-paragraph moveRange across intermediate Forms-protected paragraph must reject.
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Sec1Open</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec2Protected</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>LockedRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec3Protected</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec4Open</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
    );
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut forms_s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let paras = crate::commands::collect_story_paragraphs(forms_s.package().main_part());
    assert_eq!(paras.len(), 5);
    let p_open_start = paras[0];
    let p_open_end = paras[4];
    let part_id = forms_s.package().main_part_id().clone();
    forms_s
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: p_open_start,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    let move_forms_err = exec(
        &mut forms_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": p_open_start.0,
            "sourceStartOffset": 2,
            "sourceEndParagraphId": p_open_end.0,
            "sourceEndOffset": 4,
            "targetParagraphId": p_open_end.0,
            "targetOffset": 6,
            "copy": false
        }),
    )
    .expect_err("moveRange spanning intermediate Forms-protected paragraphs must reject");
    assert!(matches!(
        move_forms_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    // 2. Explicit rowId targeting a Forms-protected row from an unprotected caret must reject.
    fn find_first_tr(elem: &OoxmlElement) -> Option<rocx_contracts::NodeId> {
        if elem.is_wml("tr") {
            return Some(elem.id);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(found) = find_first_tr(ce)
            {
                return Some(found);
            }
        }
        None
    }
    let tbl_row_id = find_first_tr(&forms_s.package().main_part().root).expect("table row id");
    let row_forms_err = exec(
        &mut forms_s,
        "table.rowHeight",
        json!({ "rowId": tbl_row_id.0, "heightTwips": 720, "rule": "exact" }),
    )
    .expect_err("table.rowHeight with explicit Forms-protected rowId must reject");
    assert!(matches!(
        row_forms_err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));

    // 3. Unprotected multi-paragraph moveRange with target_idx == end_idx roundtrip.
    let mut multi_s = blank_session();
    exec(
        &mut multi_s,
        "edit.insertText",
        json!({ "text": "Hello World" }),
    )
    .unwrap();
    exec(&mut multi_s, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut multi_s,
        "edit.insertText",
        json!({ "text": "Foo Bar" }),
    )
    .unwrap();
    let mparas = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
    assert_eq!(mparas.len(), 2);
    let mp0 = mparas[0];
    let mp1 = mparas[1];
    exec(
        &mut multi_s,
        "edit.moveRange",
        json!({
            "sourceStartParagraphId": mp0.0,
            "sourceStartOffset": 6,
            "sourceEndParagraphId": mp1.0,
            "sourceEndOffset": 4,
            "targetParagraphId": mp1.0,
            "targetOffset": 7,
            "copy": false
        }),
    )
    .unwrap();
    let after_paras = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
    assert_eq!(after_paras.len(), 2);
    let ap0 = rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[0])
        .unwrap();
    let ap1 = rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[1])
        .unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(ap0),
        "Hello BarWorld"
    );
    assert_eq!(rocx_store::project_final_paragraph_text(ap1), "Foo ");
    exec(&mut multi_s, "edit.undo", json!({})).unwrap();
    let undo_p0 =
        rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp0).unwrap();
    let undo_p1 =
        rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp1).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(undo_p0),
        "Hello World"
    );
    assert_eq!(rocx_store::project_final_paragraph_text(undo_p1), "Foo Bar");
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

#[test]
fn header_footer_enter_navigate_distances_and_close_round_trip() {
    use crate::slots::{ContextKind, RIBBON_TABS, execute_slot, slot_state};

    let mut session = blank_session();
    exec(&mut session, "edit.insertText", json!({ "text": "Sec 1" })).unwrap();
    exec(&mut session, "section.pageBreak", json!({})).unwrap();
    exec(&mut session, "edit.insertText", json!({ "text": "Sec 2" })).unwrap();

    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "enter",
            "kind": "header",
            "type": "default",
            "sectionIndex": 0,
            "createIfMissing": true
        }),
    )
    .unwrap();
    assert!(matches!(
        session.selection().story(),
        StoryScope::HeaderFooter { .. }
    ));

    let st = exec(&mut session, "headerFooter.state", json!({})).unwrap();
    assert_eq!(st.data["sectionCount"], 2);
    assert_eq!(st.data["sectionIndex"], 0);
    assert_eq!(st.data["activeKind"], "header");
    assert_eq!(st.data["activeType"], "default");
    assert_eq!(st.data["inHeaderFooter"], true);

    execute_slot(&mut session, "headerFooter.insertDate", None).unwrap();
    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "setDistances",
            "sectionIndex": 0,
            "headerDistanceTwips": 500,
            "footerDistanceTwips": 850
        }),
    )
    .unwrap();
    let st_dist = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 0 }),
    )
    .unwrap();
    assert_eq!(st_dist.data["headerDistanceTwips"], 500);
    assert_eq!(st_dist.data["footerDistanceTwips"], 850);

    assert_hf_navigation_and_slots(&mut session);

    let hf_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::HeaderFooter))
        .expect("headerFooter tab");
    assert_eq!(hf_tab.groups.len(), 5);

    exec(
        &mut session,
        "insert.headerFooter",
        json!({ "action": "close" }),
    )
    .unwrap();
    assert_eq!(session.selection().story(), &StoryScope::Body);
    assert!(!slot_state(&session, "headerFooter.close").enabled);
}

#[test]
fn header_footer_set_distances_targets_empty_trailing_section_without_clobbering_section_one() {
    use rocx_store::{SectionBreakType, TransactionOptions, TreeDocOp};
    let mut session = blank_session();
    let p0 = session.store().body().index().paragraphs()[0];
    // Place a section break directly on the sole paragraph so section 1 (trailing) has 0 paragraphs.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: Some(SectionBreakType::NextPage),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

    exec(
        &mut session,
        "insert.headerFooter",
        json!({
            "action": "setDistances",
            "sectionIndex": 1,
            "headerDistanceTwips": 480,
            "footerDistanceTwips": 960
        }),
    )
    .unwrap();

    let s0 = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 0 }),
    )
    .unwrap();
    let s1 = exec(
        &mut session,
        "headerFooter.state",
        json!({ "sectionIndex": 1 }),
    )
    .unwrap();
    assert_eq!(s0.data["headerDistanceTwips"], 720);
    assert_eq!(s0.data["footerDistanceTwips"], 720);
    assert_eq!(s1.data["headerDistanceTwips"], 480);
    assert_eq!(s1.data["footerDistanceTwips"], 960);
}

#[test]
fn table_formula_layout_and_command_refresh_round_trip() {
    use crate::slots::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};
    use rocx_store::{TransactionOptions, TreeDocOp, validate_package_invariants};

    let mut session = blank_session();
    let tbl = exec(
        &mut session,
        "table.insert",
        json!({ "rows": 3, "cols": 2, "columnWidthsTwips": [2400, 2400] }),
    )
    .expect("insert table");
    let table_id = rocx_contracts::NodeId(tbl.data["tableId"].as_u64().unwrap());
    let cell_ids: Vec<rocx_contracts::NodeId> = tbl.data["cellIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| rocx_contracts::NodeId(v.as_u64().unwrap()))
        .collect();
    let part_id = session.package().main_part_id().clone();

    let p00 = super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[0]).unwrap(),
    )
    .unwrap();
    let p10 = super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[2]).unwrap(),
    )
    .unwrap();
    let p20 = super::first_paragraph_inside(
        rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[4]).unwrap(),
    )
    .unwrap();

    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p00,
                    offset: 0,
                    text: "10".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: p10,
                    offset: 0,
                    text: "25".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();

    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p20,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    assert!(slot_descriptor("table.formula").is_some());
    assert!(slot_state(&session, "table.formula").enabled);
    let table_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Table))
        .expect("contextual Table tab");
    assert!(
        table_tab
            .groups
            .iter()
            .any(|g| g.id == "table.data" && g.slots.contains(&"table.formula"))
    );

    let res = exec(
        &mut session,
        "table.formula",
        json!({ "formula": "=SUM(ABOVE)", "numberFormat": "$#,##0.00" }),
    )
    .expect("table.formula executes");
    assert_eq!(res.data["result"], "$35.00");

    // Update cell (1,0) and verify table.refreshFormulas updates the cached result.
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p10,
                offset: 2,
                text: "0".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let refreshed = exec(
        &mut session,
        "table.refreshFormulas",
        json!({ "tableId": table_id.0 }),
    )
    .expect("table.refreshFormulas executes");
    assert_eq!(refreshed.data["tableId"], table_id.0);
    let updated_p20 =
        rocx_store::ops::find_element_in_part(session.package().main_part(), p20).unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(updated_p20),
        "$260.00"
    );

    // Layout reflects evaluated value immediately even before refresh if edited again.
    let root_p = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p00,
                    offset: 2,
                    text: "0".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: root_p,
                    offset: 0,
                    text: "$350.00".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let doc = session.ensure_layout().expect("layout snapshot");
    let tbl_box = doc
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .find_map(|b| match b {
            rocx_layout::BlockBox::Table(t) => Some(t),
            _ => None,
        })
        .expect("laid-out table");
    let ref_glyphs: Vec<u32> = doc.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(p) if p.paragraph_id == root_p => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
        .collect();
    let laid_out_cell_glyphs: Vec<u32> = tbl_box.rows[2].cells[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            rocx_layout::BlockBox::Paragraph(p) => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
        .collect();
    assert!(!ref_glyphs.is_empty());
    assert_eq!(laid_out_cell_glyphs, ref_glyphs);

    validate_package_invariants(session.package()).expect("valid package invariants");
    assert!(session.undo().is_some());
    assert!(session.redo().is_some());
}

#[test]
fn table_sort_and_convert_commands_update_selection_and_respect_readonly() {
    use rocx_contracts::NodeId;
    use rocx_store::{NodeKind, OoxmlNode, TransactionOptions, TreeDocOp};

    use crate::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let p0 = session.store().body().index().paragraphs()[0];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Item,Score".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p0,
                    offset: "Item,Score".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p1 = session.store().body().index().paragraphs()[1];
    session
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::InsertText {
                    paragraph_id: p1,
                    offset: 0,
                    text: "Zebra,10".to_owned(),
                },
                TreeDocOp::SplitParagraph {
                    paragraph_id: p1,
                    offset: "Zebra,10".len(),
                    tail_style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .unwrap();
    let p2 = session.store().body().index().paragraphs()[2];
    session
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: p2,
                offset: 0,
                text: "Apple,20".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();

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
                    part_id: part_id.clone(),
                    paragraph_id: p2,
                    utf16_offset: 8,
                },
            )
            .unwrap(),
        )
        .unwrap();

    // Slot and Ribbon group wiring checks.
    assert!(slot_descriptor("table.convertTextToTable").is_some());
    assert!(slot_descriptor("table.sort").is_some());
    assert!(slot_descriptor("table.convertTableToText").is_some());
    let insert_tab = RIBBON_TABS.iter().find(|t| t.id == "insert").unwrap();
    assert!(
        insert_tab
            .groups
            .iter()
            .any(|g| g.id == "insert.tables" && g.slots.contains(&"table.convertTextToTable"))
    );
    let table_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Table))
        .unwrap();
    assert!(table_tab.groups.iter().any(|g| {
        g.id == "table.data"
            && g.slots.contains(&"table.sort")
            && g.slots.contains(&"table.convertTableToText")
    }));

    assert!(slot_state(&session, "table.convertTextToTable").enabled);
    assert!(!slot_state(&session, "table.sort").enabled);

    let conv_res = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "comma" }),
    )
    .expect("table.convertTextToTable executes");
    let tbl_id = NodeId(conv_res.data["tableId"].as_u64().unwrap());
    assert_eq!(session.store().body().index().tables().len(), 1);
    // Selection moved inside newly created table's first cell.
    let sel_para = session.ordered_selection().start.paragraph_id;
    assert!(
        rocx_store::ops::find_element_in_part(session.package().main_part(), sel_para).is_some()
    );
    assert!(slot_state(&session, "table.sort").enabled);
    assert!(slot_state(&session, "table.convertTableToText").enabled);

    exec(
        &mut session,
        "table.sort",
        json!({
            "tableId": tbl_id.0,
            "hasHeaderRow": true,
            "caseSensitive": false,
            "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
        }),
    )
    .expect("table.sort executes");

    let tbl = rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id).unwrap();
    let row1_cell0 = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .nth(1)
        .and_then(|tr| {
            tr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == NodeKind::TableCell)
        })
        .and_then(|tc| super::first_paragraph_inside(tc))
        .unwrap();
    assert_eq!(
        rocx_store::project_final_paragraph_text(
            rocx_store::ops::find_element_in_part(session.package().main_part(), row1_cell0)
                .unwrap()
        ),
        "Apple"
    );

    let to_text_res = exec(
        &mut session,
        "table.convertTableToText",
        json!({ "tableId": tbl_id.0, "separator": "tab" }),
    )
    .expect("table.convertTableToText executes");
    assert!(session.store().body().index().tables().is_empty());
    let first_new_p = NodeId(to_text_res.data["paragraphIds"][0].as_u64().unwrap());
    assert_eq!(session.ordered_selection().start.paragraph_id, first_new_p);

    // Read-only protection disables slots and rejects command execution.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(!slot_state(&session, "table.convertTextToTable").enabled);
    assert!(!slot_state(&session, "table.sort").enabled);
    let err = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "tab" }),
    )
    .expect_err("readOnly rejects table.convertTextToTable");
    assert!(matches!(
        err,
        CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ));
}

fn new_normal_session() -> EditorSession {
    let tpl = rocx_store::embedded_default_normal_dotx();
    let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
    EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
}

#[test]
fn caption_tof_cross_ref_and_update_all_commands_round_trip() {
    use crate::slots::slot_state;

    let mut session = new_normal_session();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "System Overview" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();

    let cap_res = exec(
        &mut session,
        "insert.caption",
        json!({
            "anchorParagraphId": p0.0,
            "label": "Figure",
            "text": "Architecture",
            "separator": ": ",
            "position": "below"
        }),
    )
    .expect("insert.caption");
    let cap_id = rocx_contracts::NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());

    let tof_res = exec(
        &mut session,
        "insert.tableOfFigures",
        json!({
            "insertAfterParagraphId": p0.0,
            "label": "Figure",
            "includeLabelAndNumber": true,
            "hyperlink": true
        }),
    )
    .expect("insert.tableOfFigures");
    assert!(tof_res.data["tofId"].as_u64().is_some());

    let targets = exec(
        &mut session,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "caption" }),
    )
    .expect("doc.crossReferenceTargets");
    let list = targets.data["targets"].as_array().expect("targets array");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["paragraphId"], cap_id.0);

    exec(
        &mut session,
        "insert.crossReference",
        json!({
            "targetKind": "caption",
            "paragraphId": cap_id.0,
            "insertAs": "labelAndNumber",
            "hyperlink": true
        }),
    )
    .expect("insert.crossReference");

    let upd = exec(&mut session, "fields.updateAll", json!({})).expect("fields.updateAll");
    assert!(upd.data.get("updatedCount").is_some());
    assert!(slot_state(&session, "insert.caption").enabled);
    assert!(slot_state(&session, "insert.tableOfFigures").enabled);
    assert!(slot_state(&session, "insert.crossReference").enabled);
    assert!(slot_state(&session, "fields.updateAll").enabled);

    // ReadOnly protection rejects mutations while allowing doc.crossReferenceTargets.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(
        exec(&mut session, "doc.crossReferenceTargets", json!({})).is_ok(),
        "readOnly must still allow doc.crossReferenceTargets"
    );
    for cmd_name in [
        "insert.caption",
        "insert.tableOfFigures",
        "insert.crossReference",
        "fields.updateAll",
    ] {
        let err =
            exec(&mut session, cmd_name, json!({})).expect_err("readOnly must reject mutation");
        assert!(matches!(
            err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
    }
}

#[test]
fn cross_reference_all_kinds_update_all_undo_redo_and_rejections() {
    let mut s = new_normal_session();
    let p0 = s.store().body().index().paragraphs()[0];
    exec(&mut s, "edit.insertText", json!({ "text": "Heading One" })).unwrap();
    exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).unwrap();

    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    let p1 = s.store().body().index().paragraphs()[1];
    exec(&mut s, "edit.insertText", json!({ "text": "List Step" })).unwrap();
    exec(&mut s, "paragraph.listToggle", json!({ "kind": "ordered" })).unwrap();

    exec(&mut s, "insert.footnote", json!({ "text": "Ref note" })).unwrap();
    let fn_targets = exec(
        &mut s,
        "doc.crossReferenceTargets",
        json!({ "targetKind": "footnote" }),
    )
    .unwrap();
    let fn_id = fn_targets.data["targets"][0]["noteId"].as_i64().unwrap();
    exec(
        &mut s,
        "insert.bookmark",
        json!({ "paragraphId": p0.0, "start": 0, "end": 7, "name": "UserBm" }),
    )
    .unwrap();

    let cap = exec(
        &mut s,
        "insert.caption",
        json!({
            "anchorParagraphId": p1.0,
            "label": "Table",
            "text": "Metrics",
            "position": "below",
            "includeChapterNumber": true
        }),
    )
    .unwrap();
    let cap_id = cap.data["captionParagraphId"].as_u64().unwrap();

    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    let refs_pid = s
        .store()
        .body()
        .index()
        .paragraphs()
        .last()
        .copied()
        .unwrap();
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        rocx_layout::CaretPosition {
            part_id: s.package().main_part_id().clone(),
            paragraph_id: refs_pid,
            utf16_offset: 0,
        },
    ))
    .unwrap();

    // Test caption labelAndNumber -> produces "Table 1" (not ": Metrics") and creates deterministic _RefLbl bookmark.
    let r_cap_lbl = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "caption", "paragraphId": cap_id, "insertAs": "labelAndNumber", "hyperlink": true }),
        )
        .unwrap();
    assert_eq!(r_cap_lbl.data["bookmarkCreated"], true);
    assert!(
        r_cap_lbl.data["instruction"]
            .as_str()
            .unwrap()
            .contains("REF _RefLbl")
    );

    // Heading full paragraph gets deterministic `_Ref...` (reused on subsequent refs), Bookmark uses `UserBm`.
    let r_hdg = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "pageNumber", "hyperlink": false }),
        )
        .unwrap();
    assert_eq!(r_hdg.data["bookmarkCreated"], true);
    let hdg_bm = r_hdg.data["bookmark"].as_str().unwrap().to_owned();
    assert_eq!(r_hdg.data["instruction"], format!("PAGEREF {hdg_bm}"));
    let r_pos = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "aboveBelow" }),
    )
    .unwrap();
    assert_eq!(r_pos.data["bookmarkCreated"], false);
    assert_eq!(r_pos.data["bookmark"], hdg_bm);
    assert_eq!(r_pos.data["placeholder"], "above");

    let r_bm = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "bookmark", "bookmark": "UserBm", "insertAs": "text" }),
    )
    .unwrap();
    assert_eq!(r_bm.data["placeholder"], "Heading");

    exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "numberedItem", "paragraphId": p1.0, "insertAs": "text" }),
    )
    .unwrap();
    let r_fn = exec(
        &mut s,
        "insert.crossReference",
        json!({ "targetKind": "footnote", "noteId": fn_id, "insertAs": "noteNumber" }),
    )
    .unwrap();
    assert!(
        r_fn.data["instruction"]
            .as_str()
            .unwrap()
            .starts_with("NOTEREF _RefNote")
    );

    // Insert another caption above p0 BEFORE TOF so updateAll has stale TOC/TOF/SEQ/REF/Formula work to refresh.
    exec(
        &mut s,
        "insert.tableOfFigures",
        json!({ "label": "Table", "includeLabelAndNumber": false }),
    )
    .unwrap();
    exec(
            &mut s,
            "insert.caption",
            json!({ "anchorParagraphId": p0.0, "label": "Table", "text": "Early", "position": "above" }),
        )
        .unwrap();
    // Add a header with a PAGE field so updateAll updates Body + Header atomically under HistoryGroup.
    exec(
        &mut s,
        "insert.headerFooter",
        json!({ "action": "create", "kind": "header", "type": "default" }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.pageField",
        json!({ "kind": "page", "placeholder": "99" }),
    )
    .unwrap();

    // Update all fields in one undo step, then verify undo & redo restore pre/post update state cleanly.
    let before_pkg = s.package().clone();
    let upd = exec(&mut s, "fields.updateAll", json!({})).expect("updateAll");
    assert!(upd.changed);
    assert!(upd.data["updatedCount"].as_u64().unwrap() >= 2);
    let after_pkg = s.package().clone();
    assert_ne!(&before_pkg, &after_pkg);
    s.undo().expect("undo updateAll in 1 step");
    assert_eq!(s.package(), &before_pkg);
    s.redo().expect("redo updateAll in 1 step");
    assert_eq!(s.package(), &after_pkg);

    // Input validation rejections.
    assert!(exec(&mut s, "insert.caption", json!({ "position": "left" })).is_err());
    assert!(
        exec(
            &mut s,
            "insert.caption",
            json!({ "includeChapterLevel": 10 })
        )
        .is_err()
    );
    assert!(exec(&mut s, "insert.caption", json!({ "unknown": 1 })).is_err());
    assert!(exec(&mut s, "insert.tableOfFigures", json!({ "unknown": 1 })).is_err());
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "bad" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "insertAs": "bad" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "bookmark" })
        )
        .is_err()
    );
    assert!(exec(&mut s, "fields.updateAll", json!({ "extra": true })).is_err());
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

#[test]
fn tof_omit_label_and_number_strips_prefixes_matching_layout_synthesis() {
    use rocx_contracts::NodeId;
    use rocx_store::{TransactionOptions, TreeDocOp};

    // Case 1: Space separator ("Figure 1 Architecture") + case-insensitive label ("figure")
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "Architecture",
                "separator": " ",
                "position": "below"
            }),
        )
        .unwrap();
        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["Architecture".len()]);
        assert_eq!(stored_before, vec!["Architecture\t1".to_owned()]);

        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let stored_after =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        assert_eq!(stored_after, vec!["Architecture\t1".to_owned()]);
    }

    // Case 2: Dash separator with internal colon ("Figure 1 - A: B") must yield "A: B", not "B"
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "A: B",
                "separator": " - ",
                "position": "below"
            }),
        )
        .unwrap();
        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "Figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["A: B".len()]);
        assert_eq!(stored_before, vec!["A: B\t1".to_owned()]);

        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let stored_after =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        assert_eq!(stored_after, vec!["A: B\t1".to_owned()]);
    }

    // Case 3: Caption paragraph text has lowercase label ("figure 1 - Topic") while SEQ label is "Figure"
    {
        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
        let cap_res = exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "Topic",
                "separator": " - ",
                "position": "below"
            }),
        )
        .unwrap();
        let cap_id = NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());
        // Replace leading "Figure" with lowercase "figure" in caption paragraph.
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::DeleteText {
                        paragraph_id: cap_id,
                        start: 0,
                        end: 6,
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: cap_id,
                        offset: 0,
                        text: "figure".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();

        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "Figure",
                "includeLabelAndNumber": false,
                "hyperlink": false
            }),
        )
        .unwrap();
        let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

        let stored_before =
            extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
        let layout = session.ensure_print_layout_arc().unwrap();
        let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
        assert_eq!(synth_glyph_counts, vec!["Topic".len()]);
        assert_eq!(stored_before, vec!["Topic\t1".to_owned()]);
    }
}

#[test]
fn concordance_auto_mark_respects_sandbox_caps_and_marks_atomically() {
    use crate::sandbox::PathSandbox;
    use rocx_contracts::EngineError;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_red_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let conc_path = allowed_dir.join("terms.tsv");
    std::fs::write(&conc_path, "# comment\n\nRust\tProgramming:Rust\n").unwrap();
    let outside_path = outside_dir.join("evil.tsv");
    std::fs::write(&outside_path, "Rust\tEvil\n").unwrap();

    let cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
        ..SessionConfig::default()
    };
    let mut session =
        EditorSession::from_package(OoxmlPackage::new_blank(), None, cfg).expect("session");
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Rust and Rustacean and Rust." }),
    )
    .unwrap();

    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": outside_path.to_string_lossy() })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    let res = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .expect("concordance applied");
    assert_eq!(res.data["markedCount"], json!(2));

    let big_path = allowed_dir.join("huge.tsv");
    std::fs::write(&big_path, vec![b'a'; 1_048_577]).unwrap();
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": big_path.to_string_lossy() })
        ),
        Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn concordance_auto_mark_rejects_unc_traversal_symlinks_caps_protected_and_skips_fields() {
    use crate::sandbox::PathSandbox;
    use rocx_contracts::EngineError;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_edge_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let outside_file = outside_dir.join("secret.tsv");
    std::fs::write(&outside_file, "Rust\tSecret\n").unwrap();

    let make_session = |pkg: OoxmlPackage| {
        let cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
            ..SessionConfig::default()
        };
        EditorSession::from_package(pkg, None, cfg).expect("session")
    };

    let mut session = make_session(OoxmlPackage::new_blank());

    // UNC path rejected.
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": r"\\server\share\terms.tsv" })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    // Parent traversal `..` escaping sandbox rejected.
    let trav = allowed_dir.join("..").join("outside").join("secret.tsv");
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": trav.to_string_lossy() })
        ),
        Err(CommandError::SandboxViolation(_))
    ));

    // Symlink escaping sandbox AND in-sandbox leaf symlink rejected when OS supports symlinks.
    let good_conc = allowed_dir.join("terms.tsv");
    std::fs::write(&good_conc, "Alpha\tMainAlpha\nBeta\tMainBeta:SubBeta\n").unwrap();
    let escape_link = allowed_dir.join("escape_link.tsv");
    let leaf_link = allowed_dir.join("leaf_link.tsv");
    #[cfg(unix)]
    let linked_escape = std::os::unix::fs::symlink(&outside_file, &escape_link).is_ok();
    #[cfg(windows)]
    let linked_escape = std::os::windows::fs::symlink_file(&outside_file, &escape_link).is_ok();
    if linked_escape {
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": escape_link.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));
    }
    #[cfg(unix)]
    let linked_leaf = std::os::unix::fs::symlink(&good_conc, &leaf_link).is_ok();
    #[cfg(windows)]
    let linked_leaf = std::os::windows::fs::symlink_file(&good_conc, &leaf_link).is_ok();
    if linked_leaf {
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": leaf_link.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));
    }

    // Exact 2_000 rule cap succeeds, while 2_001 fails with ResourceLimitExceeded.
    let mut ok_2000 = String::new();
    for i in 0..2_000 {
        ok_2000.push_str(&format!("Term{i}\tEntry{i}\n"));
    }
    let max_ok_path = allowed_dir.join("rules2000.tsv");
    std::fs::write(&max_ok_path, ok_2000.as_bytes()).unwrap();
    let over_path = allowed_dir.join("rules2001.tsv");
    let mut bad_2001 = ok_2000;
    bad_2001.push_str("Term2000\tEntry2000\n");
    std::fs::write(&over_path, bad_2001.as_bytes()).unwrap();
    assert!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": max_ok_path.to_string_lossy() })
        )
        .is_ok()
    );
    assert!(matches!(
        exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": over_path.to_string_lossy() })
        ),
        Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
    ));

    // Body skipping: XE, TOC, INDEX, REF field, hyperlink, locked SDT, delText, vanish, and duplicate offset XE.
    let xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p>
                        <w:r><w:t>Alpha</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> XE "MainAlpha" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> and Beta plus </w:t></w:r>
                        <w:hyperlink w:anchor="bm"><w:r><w:t>Alpha</w:t></w:r></w:hyperlink>
                        <w:r><w:rPr><w:vanish/></w:rPr><w:t>Alpha</w:t></w:r>
                        <w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Alpha</w:delText></w:r></w:del>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="2"/><w:lock w:val="contentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="3"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Alpha 1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let pkg_from_xml = |doc_xml: &str| {
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    };
    let pkg = pkg_from_xml(&xml);
    let mut skip_session = make_session(pkg);
    let pre_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();

    // Only "Beta" in editable paragraph 0 should be marked (Alpha already has MainAlpha at offset 5, and other Alphas are hyperlink/vanish/del/locked/INDEX).
    let conc_res = exec(
        &mut skip_session,
        "index.applyConcordance",
        json!({ "path": good_conc.to_string_lossy() }),
    )
    .expect("concordance on mixed doc");
    assert_eq!(conc_res.data["markedCount"], json!(1));

    // Atomic single-transaction undo & redo.
    skip_session.undo().unwrap();
    let after_undo_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert_eq!(after_undo_xml, pre_xml);
    skip_session.redo().unwrap();
    let post_redo_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(post_redo_xml.contains("MainBeta:SubBeta"));

    // markAll single-transaction undo & redo (trailing space separates from "Alpha").
    exec(
        &mut skip_session,
        "edit.insertText",
        json!({ "text": "Gamma Gamma " }),
    )
    .unwrap();
    let ma = exec(
        &mut skip_session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Gamma", "markAll": true }),
    )
    .expect("markAll");
    assert_eq!(ma.data["markedCount"], json!(2));
    skip_session.undo().unwrap();

    // ReadOnly document protection blocks all Index/TC/XE/Concordance mutations before disk read.
    exec(
        &mut skip_session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    for (cmd, params) in [
        (
            "index.applyConcordance",
            json!({ "path": good_conc.to_string_lossy() }),
        ),
        ("insert.markIndexEntry", json!({ "mainEntry": "Blocked" })),
        (
            "insert.markTcEntry",
            json!({ "text": "Blocked", "level": 1 }),
        ),
        ("insert.index", json!({ "columns": 2 })),
    ] {
        let err = exec(&mut skip_session, cmd, params)
            .expect_err("ReadOnly must reject Index/TC/XE commands");
        assert!(
            matches!(
                err,
                CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
            ),
            "unexpected error for {cmd}: {err:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tc_xe_and_fields_update_all_rebuilds_index_and_settles_two_passes() {
    use rocx_contracts::NodeId;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Page</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="99"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \f C </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Old TOC</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="SpanBm"/><w:r><w:t>Range Start</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler One</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Range End and Compiler Two</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler Three and Late TC</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let paras = session.store().body().index().paragraphs().to_vec();
    let p0 = paras[0];
    let p_page2 = paras[3];
    let p_page3 = paras[4];
    let p_page4 = paras[5];
    let p_page5 = paras[6];

    let toc_id = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sdt"))
        .unwrap()
        .id;

    // Insert INDEX SDT after p0 (before the TOC and page-1 break paragraph).
    let idx_res = exec(
        &mut session,
        "insert.index",
        json!({
            "insertAfterParagraphId": p0.0,
            "columns": 2,
            "headingLetter": true,
            "runIn": false
        }),
    )
    .expect("insert index");
    let index_id = NodeId(idx_res.data["indexId"].as_u64().unwrap());

    let p4_len = "Range End and Compiler Two".encode_utf16().count();
    for (pid, text_off) in [
        (p_page3, "Compiler One".len()),
        (p_page4, p4_len),
        (p_page5, "Compiler Three".len()),
    ] {
        exec(
            &mut session,
            "insert.markIndexEntry",
            json!({
                "paragraphId": pid.0,
                "offset": text_off,
                "mainEntry": "Compiler",
                "subEntry": "Frontend"
            }),
        )
        .unwrap();
    }
    exec(
        &mut session,
        "insert.markIndexEntry",
        json!({
            "paragraphId": p_page2.0,
            "offset": 0,
            "mainEntry": "SpanEntry",
            "rangeBookmark": "SpanBm",
            "bold": true
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.markIndexEntry",
        json!({
            "paragraphId": p_page5.0,
            "offset": 0,
            "mainEntry": "Parser",
            "crossRef": "See Compiler"
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "insert.markTcEntry",
        json!({
            "paragraphId": p_page5.0,
            "offset": 0,
            "text": "Late Chapter",
            "level": 1,
            "identifier": "C"
        }),
    )
    .unwrap();

    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll rebuilds TOC and INDEX");

    let index_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("Frontend, 3\u{2013}5")),
        "expected collapsed 3–5 range in rebuilt INDEX SDT, got {index_texts:?}"
    );
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("SpanEntry, 2\u{2013}4")),
        "expected bookmark range 2–4 in rebuilt INDEX SDT, got {index_texts:?}"
    );
    assert!(
        index_texts
            .iter()
            .any(|l| l.contains("Parser, See Compiler")),
        "expected cross-reference preserved in INDEX SDT, got {index_texts:?}"
    );

    let toc_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
    assert!(
        toc_texts.iter().any(|l| l.contains("Late Chapter\t5")),
        "expected TC entry settled on page 5 in TOC SDT, got {toc_texts:?}"
    );

    let rev_after_pass1 = session.snapshot().revision;
    let layout_pass1 = session.ensure_print_layout_arc().unwrap();
    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let index_texts_pass2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    let toc_texts_pass2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
    assert_eq!(index_texts_pass2, index_texts);
    assert_eq!(toc_texts_pass2, toc_texts);
    let layout_pass2 = session.ensure_print_layout_arc().unwrap();
    assert_eq!(layout_pass2.index_entries, layout_pass1.index_entries);
    assert_eq!(layout_pass2.bookmarks, layout_pass1.bookmarks);

    // Without TOC SDT (only INDEX SDT), second fields.updateAll pass is an exact no-op with identical layout_hash.
    let mut pure_idx_session = session;
    pure_idx_session
        .transact_story(
            StoryScope::Body,
            [rocx_store::TreeDocOp::RemoveToc { toc_id }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
    let l1 = pure_idx_session.ensure_print_layout_arc().unwrap();
    let pure_second = exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
    let l2 = pure_idx_session.ensure_print_layout_arc().unwrap();
    assert!(
        !pure_second.changed && rev_after_pass1 != pure_idx_session.snapshot().revision,
        "pure INDEX fields.updateAll must settle with changed == false on pass 2"
    );
    assert_eq!(l1.layout_hash(), l2.layout_hash());
}

#[test]
fn mark_all_and_concordance_skip_revision_adjacent_and_rpr_change_matches_atomically() {
    use crate::sandbox::PathSandbox;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let root = std::env::temp_dir().join(format!(
        "rocx_conc_rev_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let conc_path = root.join("rev_terms.tsv");
    std::fs::write(&conc_path, "Cargo\tTooling:Cargo\nRust\tLang:Rust\n").unwrap();

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t> added</w:t></w:r></w:ins>
                        <w:r><w:t xml:space="preserve"> clean Rust </w:t></w:r>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:del w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText> old</w:delText></w:r></w:del>
                        <w:r><w:t xml:space="preserve"> </w:t></w:r>
                        <w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Rust</w:t></w:r>
                        <w:r><w:t xml:space="preserve"> and Rust.</w:t></w:r>
                    </w:p>
                    <w:p><w:r><w:t>Cargo and Rust.</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let cfg = SessionConfig {
        sandbox: PathSandbox::confined(vec![root.clone()], vec![]),
        ..SessionConfig::default()
    };
    let mut session = EditorSession::from_package(pkg, None, cfg).unwrap();

    let ma = exec(
        &mut session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Rust", "markAll": true }),
    )
    .expect("markAll must skip revision-touched occurrences without aborting clean matches");
    assert_eq!(ma.data["markedCount"], json!(3));

    session.undo().unwrap();
    let conc = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .expect("concordance must skip revision-touched occurrences without aborting clean matches");
    assert_eq!(conc.data["markedCount"], json!(4));

    let layout = session.ensure_print_layout_arc().unwrap();
    assert_eq!(layout.index_entries.len(), 4);
    assert_eq!(
        layout
            .index_entries
            .iter()
            .filter(|e| e.main_entry == "Lang")
            .count(),
        3
    );
    assert_eq!(
        layout
            .index_entries
            .iter()
            .filter(|e| e.main_entry == "Tooling")
            .count(),
        1
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mark_all_and_concordance_align_utf16_offsets_across_pict_and_object() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml">
                <w:body>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust 😀 tail</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Rust</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict><w:t>AfterBox Rust</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let ma = exec(
        &mut session,
        "insert.markIndexEntry",
        json!({ "mainEntry": "Rust", "markAll": true }),
    )
    .expect("markAll after pict/object must align UTF-16 offsets");
    assert_eq!(ma.data["markedCount"], json!(3));

    // Verify XE in paragraph 0 sits exactly between "Alpha Rust" and " 😀 tail" (not shifted).
    let xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    assert!(
            xml.contains(
                r#"<w:t>Rust</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE &quot;Rust&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> 😀 tail</w:t>"#
            ),
            "expected XE immediately after Rust before surrogate emoji, got: {xml}"
        );
}

#[test]
fn insert_index_persists_entry_type_and_separator_across_update_all_and_reload() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Anchor</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Water</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Water:Boiling" \f "chem" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:p><w:r><w:t>Widget</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Widget" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];

    let idx_res = exec(
        &mut session,
        "insert.index",
        json!({
            "insertAfterParagraphId": p0.0,
            "columns": 3,
            "headingLetter": true,
            "runIn": true,
            "entryType": "chem",
            "separator": "; "
        }),
    )
    .expect("insert.index");
    let index_id = rocx_contracts::NodeId(idx_res.data["indexId"].as_u64().unwrap());

    let sdt_elem = rocx_store::ops::find_element_in_part(session.package().main_part(), index_id)
        .expect("index sdt");
    let instr =
        super::extract_sdt_field_instruction_by_kw(sdt_elem, "INDEX").expect("INDEX instruction");
    let parsed = rocx_layout::parse_index_spec(&instr).expect("parsed INDEX spec");
    assert_eq!(parsed.columns, 3);
    assert_eq!(parsed.heading_template.as_deref(), Some("A"));
    assert!(parsed.run_in);
    assert_eq!(parsed.entry_type.as_deref(), Some("chem"));
    assert_eq!(parsed.separator, "; ");

    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
    let texts = extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
    assert!(
        texts.iter().any(|t| t == "Water; Boiling; 1"),
        "expected filtered chem entry with `; ` separator after updateAll, got {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("Widget")),
        "untyped Widget must stay filtered out by \\f \"chem\", got {texts:?}"
    );

    let bytes = session.package().to_bytes().unwrap();
    let reloaded_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut reloaded =
        EditorSession::from_package(reloaded_pkg, None, SessionConfig::default()).unwrap();
    exec(&mut reloaded, "fields.updateAll", json!({})).expect("updateAll after reload");
    let reloaded_sdt = reloaded
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| super::is_index_sdt_elem(e))
        .expect("reloaded index sdt");
    let reloaded_instr = super::extract_sdt_field_instruction_by_kw(reloaded_sdt, "INDEX")
        .expect("reloaded INDEX instr");
    let reloaded_spec = rocx_layout::parse_index_spec(&reloaded_instr).expect("reloaded spec");
    assert_eq!(reloaded_spec.entry_type.as_deref(), Some("chem"));
    assert_eq!(reloaded_spec.separator, "; ");
    let reloaded_texts =
        extract_sdt_content_paragraph_texts(reloaded.package().main_part(), reloaded_sdt.id);
    assert_eq!(reloaded_texts, texts);
}

#[test]
fn citations_and_bibliography_settle_ieee_numbering_and_style_switch() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "edit.insertText",
        json!({ "paragraphId": p0.0, "offset": 0, "text": "First  and second ." }),
    )
    .unwrap();

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "Rust Architecture",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .expect("upsert Zeta24");
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Alpha20",
            "sourceType": "JournalArticle",
            "title": "Typography",
            "authors": [{ "first": "Bob", "middle": "", "last": "Alpha" }],
            "year": "2020",
            "journalName": "Doc Eng",
            "volume": "4",
            "pages": "1-12"
        }),
    )
    .expect("upsert Alpha20");

    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 6, "tag": "Zeta24" }),
    )
    .expect("insert citation Zeta24");
    let len_after_first = super::project_final_paragraph_text(
        super::find_element_in_part(session.package().main_part(), p0).unwrap(),
    )
    .encode_utf16()
    .count();
    exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": len_after_first - 1, "tag": "Alpha20", "pages": "7" }),
        )
        .expect("insert citation Alpha20");

    let bib_res = exec(
        &mut session,
        "bibliography.insertBibliography",
        json!({ "insertAfterParagraphId": p0.0, "title": "References" }),
    )
    .expect("insertBibliography");
    let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

    // Default APA: alphabetical Alpha20 before Zeta24.
    let (_, apa_fields) = session.collect_settled_field_values().expect("apa settled");
    let apa_vals: Vec<&String> = apa_fields.values().collect();
    assert!(
        apa_vals.iter().any(|v| v.as_str() == "(Zeta, 2024)"),
        "apa_vals={apa_vals:?}"
    );
    assert!(
        apa_vals.iter().any(|v| v.as_str() == "(Alpha, 2020, p. 7)"),
        "apa_vals={apa_vals:?}"
    );

    // Switch to IEEE: first-cited Zeta24 is [1], second Alpha20 is [2].
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .expect("setStyle ieee");
    exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
    let (_, ieee_fields) = session
        .collect_settled_field_values()
        .expect("ieee settled");
    let ieee_vals: Vec<&String> = ieee_fields.values().collect();
    assert!(
        ieee_vals.iter().any(|v| v.as_str() == "[1]"),
        "ieee_vals={ieee_vals:?}"
    );
    assert!(
        ieee_vals.iter().any(|v| v.as_str() == "[2, p. 7]"),
        "ieee_vals={ieee_vals:?}"
    );

    let cached_p0 = super::project_final_paragraph_text(
        super::find_element_in_part(session.package().main_part(), p0).unwrap(),
    );
    assert!(cached_p0.contains("[1]"), "cached_p0={cached_p0}");
    assert!(cached_p0.contains("[2, p. 7]"), "cached_p0={cached_p0}");

    let bib_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), bib_id);
    assert!(
        bib_texts
            .iter()
            .any(|t| t.starts_with("[1]") && t.contains("Zeta"))
    );
    assert!(
        bib_texts
            .iter()
            .any(|t| t.starts_with("[2]") && t.contains("Alpha"))
    );
}

#[test]
fn citations_and_bibliography_enforce_readonly_protection_validation_and_undo_redo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    let reg = crate::commands::builtin_registry();
    let list_meta = reg
        .meta("bibliography.listSources")
        .expect("listSources meta");
    assert!(!crate::control::is_non_idempotent_command(
        "bibliography.listSources",
        list_meta,
    ));

    let invalid_tag = exec(
        &mut session,
        "bibliography.upsertSource",
        json!({ "tag": "bad tag", "sourceType": "Book", "title": "Invalid" }),
    )
    .unwrap_err();
    assert!(matches!(
        invalid_tag,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(invalid_tag.control_error_code(), ControlErrorCode::Rejected);

    let unsafe_url = exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Web01",
            "sourceType": "InternetSite",
            "title": "Unsafe",
            "url": "javascript:alert(1)"
        }),
    )
    .unwrap_err();
    assert!(matches!(
        unsafe_url,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(unsafe_url.control_error_code(), ControlErrorCode::Rejected);

    let missing_tag = exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "MissingTag" }),
    )
    .unwrap_err();
    assert!(matches!(
        missing_tag,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
    ));
    assert_eq!(missing_tag.control_error_code(), ControlErrorCode::Rejected);

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Ref1",
            "sourceType": "Report",
            "title": "Technical Specification",
            "authors": [{ "corporate": "Acme Consortium" }],
            "year": "2025",
            "publisher": "Acme",
            "url": "https://example.org/spec"
        }),
    )
    .unwrap();
    let listed = exec(&mut session, "bibliography.listSources", json!({})).unwrap();
    assert_eq!(listed.data["selectedStyle"], "apa");
    assert_eq!(listed.data["sources"].as_array().unwrap().len(), 1);
    assert_eq!(listed.data["sources"][0]["tag"], "Ref1");

    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
    )
    .unwrap();
    let bib_res = exec(
        &mut session,
        "bibliography.insertBibliography",
        json!({ "insertAfterParagraphId": p0.0, "title": "Bibliography" }),
    )
    .unwrap();
    let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

    // Enforce ReadOnly: listSources remains allowed, all mutations blocked cleanly.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "readOnly", "enforced": true }),
    )
    .unwrap();
    assert!(exec(&mut session, "bibliography.listSources", json!({})).is_ok());
    for (cmd_id, payload) in [
        (
            "bibliography.upsertSource",
            json!({ "tag": "Ref2", "title": "Blocked" }),
        ),
        ("bibliography.deleteSource", json!({ "tag": "Ref1" })),
        ("bibliography.setStyle", json!({ "style": "ieee" })),
        (
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
        ),
        (
            "bibliography.insertBibliography",
            json!({ "insertAfterParagraphId": p0.0 }),
        ),
        (
            "bibliography.updateBibliography",
            json!({ "bibliographyId": bib_id.0 }),
        ),
    ] {
        let err = exec(&mut session, cmd_id, payload)
            .expect_err(&format!("{cmd_id} must fail under ReadOnly"));
        assert!(matches!(
            err,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    // Lift protection and verify deleteSource + updateBibliography + atomic undo/redo.
    exec(
        &mut session,
        "review.setDocumentProtection",
        json!({ "edit": "none", "enforced": false }),
    )
    .unwrap();
    exec(
        &mut session,
        "bibliography.deleteSource",
        json!({ "tag": "Ref1" }),
    )
    .unwrap();
    let upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
    assert_eq!(upd.data["updatedCount"], json!(1));
    assert!(
        rocx_store::read_bibliography_from_package(session.package())
            .sources
            .is_empty()
    );
    rocx_store::validate_package_invariants(session.package()).expect("invariants valid");

    // Undo through delete + protection toggles restores Ref1 cleanly without orphaned parts.
    while session.undo().is_some() {}
    rocx_store::validate_package_invariants(session.package()).expect("invariants after undo");
    assert!(
        rocx_store::read_bibliography_from_package(session.package())
            .sources
            .is_empty()
    );
    while session.redo().is_some() {}
    rocx_store::validate_package_invariants(session.package()).expect("invariants after redo");
}

#[test]
fn update_all_and_update_bibliography_skip_locked_and_revision_sdts_while_updating_unlocked() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Body intro</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="101"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>References</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale unlocked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="102"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Locked Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale locked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="103"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Rev Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:ins w:id="50" w:author="Editor" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale revision</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let body = session
        .package()
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))
        .unwrap();
    let top_sdts: Vec<_> = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("sdt"))
        .map(|e| e.id)
        .collect();
    assert_eq!(top_sdts.len(), 3);
    let unlocked_id = top_sdts[0];
    let locked_id = top_sdts[1];
    let rev_id = top_sdts[2];

    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "First Edition",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    exec(
        &mut session,
        "bibliography.insertCitation",
        json!({ "paragraphId": p0.0, "offset": 0, "tag": "Zeta24" }),
    )
    .unwrap();

    // Target-less bibliography.updateBibliography must skip locked & revision SDTs and update unlocked.
    let upd = exec(&mut session, "bibliography.updateBibliography", json!({}))
        .expect("target-less updateBibliography must skip locked/rev SDTs");
    assert_eq!(upd.data["updatedCount"], json!(1));
    assert!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
            .iter()
            .any(|t| t.contains("First Edition")),
        "unlocked bibliography must update"
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
        vec!["Locked Refs", "Stale locked"]
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
        vec!["Rev Refs", "Stale revision"]
    );

    // Update source title and verify fields.updateAll also updates only the unlocked SDT without aborting.
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Zeta24",
            "sourceType": "Book",
            "title": "Second Edition",
            "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
            "year": "2024",
            "publisher": "Acme"
        }),
    )
    .unwrap();
    exec(&mut session, "fields.updateAll", json!({}))
        .expect("fields.updateAll must skip locked/rev SDTs without aborting");
    assert!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
            .iter()
            .any(|t| t.contains("Second Edition")),
        "unlocked bibliography must reflect updated source via fields.updateAll"
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
        vec!["Locked Refs", "Stale locked"]
    );
    assert_eq!(
        extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
        vec!["Rev Refs", "Stale revision"]
    );

    // Explicit bibliographyId targeting locked or revision-wrapped SDTs must still reject.
    let err_locked = exec(
        &mut session,
        "bibliography.updateBibliography",
        json!({ "bibliographyId": locked_id.0 }),
    )
    .unwrap_err();
    assert!(matches!(
        err_locked,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::ContentControlLocked)
    ));
    let err_rev = exec(
        &mut session,
        "bibliography.updateBibliography",
        json!({ "bibliographyId": rev_id.0 }),
    )
    .unwrap_err();
    assert!(matches!(
        err_rev,
        crate::error::CommandError::Rejected(rocx_store::StoreRejection::TrackedChangesUnsupported)
    ));
}

#[test]
fn master_compile_book_enforces_sandbox_cycle_and_depth_caps() {
    use rocx_contracts::ControlErrorCode;

    let dir = temp_master_dir("sandbox_cycle_depth");
    let outside_dir = temp_master_dir("outside");
    let ch1_path = dir.join("ch1.docx");
    let master_path = dir.join("master.docx");
    let nested_path = dir.join("nested.docx");
    let outside_path = outside_dir.join("secret.docx");
    let bad_ext_path = dir.join("notes.txt");

    std::fs::write(&bad_ext_path, b"not docx").unwrap();
    write_chapter_docx(&ch1_path, "Chapter One Body");
    write_chapter_docx(&outside_path, "Outside Secret");
    write_master_with_subdoc_docx(&nested_path, "Nested Lead", "ch1.docx");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox: sandbox.clone(),
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Book Title" }),
    )
    .unwrap();
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // 1. Insert valid relative subdoc and verify compileBook works.
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed.data["count"], json!(1));
    assert_eq!(
        listed.data["subDocuments"][0]["targetPath"],
        json!("ch1.docx")
    );

    let out_book = dir.join("compiled.docx");
    let compiled = exec(
        &mut session,
        "master.compileBook",
        json!({
            "outputPath": out_book.to_string_lossy(),
            "insertChapterSectionBreaks": true
        }),
    )
    .unwrap();
    assert_eq!(compiled.data["chapterCount"], json!(1));
    assert!(compiled.data["pageCount"].as_u64().unwrap_or(0) >= 1);
    assert!(out_book.exists());

    // 2. Reject outside sandbox path on compileBook / insertSubDocument.
    let r_id = listed.data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": r_id }),
    )
    .unwrap();

    assert_eq!(
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "../outside/secret.docx" }),
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": outside_path.to_string_lossy() }),
    )
    .unwrap();
    assert!(matches!(
        exec(&mut session, "master.compileBook", json!({})).unwrap_err(),
        crate::error::CommandError::SandboxViolation(_)
    ));
    let outside_rel = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": outside_rel }),
    )
    .unwrap();

    // 3. Reject self-cycle (master -> master) and nested depth > 1 (master -> nested -> ch1).
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "master.docx" }),
    )
    .unwrap();
    assert!(exec(&mut session, "master.compileBook", json!({})).is_err());
    let cyc_rel = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"][0]["relId"]
        .as_str()
        .unwrap()
        .to_owned();
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": cyc_rel }),
    )
    .unwrap();

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "nested.docx" }),
    )
    .unwrap();
    assert!(exec(&mut session, "master.compileBook", json!({})).is_err());

    // 4. Reject non-.docx target on insertSubDocument.
    assert!(
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "notes.txt" }),
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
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

#[test]
fn master_unlink_reorder_inplace_compile_refreshes_fields_and_caps() {
    let dir = temp_master_dir("unlink_reorder_caps");
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_chapter_docx(&ch1_path, "Alpha Chapter");
    write_chapter_docx(&ch2_path, "Beta Chapter");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox,
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "TOC Lead" }),
    )
    .unwrap();
    let master_path = dir.join("book.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(&mut session, "insert.toc", json!({})).unwrap();
    let c1 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let c2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    let r1 = c1.data["relId"].as_str().unwrap().to_owned();
    let r2 = c2.data["relId"].as_str().unwrap().to_owned();

    exec(
        &mut session,
        "master.reorderSubDocuments",
        json!({ "relIds": [r2, r1] }),
    )
    .unwrap();
    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(
        listed.data["subDocuments"][0]["targetPath"],
        json!("ch2.docx")
    );
    assert_eq!(
        listed.data["subDocuments"][1]["targetPath"],
        json!("ch1.docx")
    );

    // Unlink ch2 inline, then undo cleanly.
    exec(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": r2, "insertSectionBreak": true }),
    )
    .unwrap();
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(1)
    );
    assert!(session.undo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(2)
    );

    // Compile in-place + single atomic undo/redo.
    let pre_subdocs = exec(&mut session, "master.listSubDocuments", json!({}))
        .unwrap()
        .data["subDocuments"]
        .clone();
    let inplace = exec(
        &mut session,
        "master.compileBook",
        json!({ "insertChapterSectionBreaks": true }),
    )
    .unwrap();
    assert_eq!(inplace.data["chapterCount"], json!(2));
    assert_eq!(inplace.data["replacedActiveDocument"], json!(true));
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(0)
    );
    let compiled_text = exec(&mut session, "doc.getText", json!({})).unwrap();
    assert!(
        compiled_text.data["text"]
            .as_str()
            .unwrap_or("")
            .contains("Beta Chapter")
    );
    assert!(
        compiled_text.data["text"]
            .as_str()
            .unwrap_or("")
            .contains("Alpha Chapter")
    );
    assert!(session.undo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["subDocuments"],
        pre_subdocs
    );
    assert!(session.redo().is_some());
    assert_eq!(
        exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["count"],
        json!(0)
    );

    // 65th chapter hits MAX_MASTER_SUBDOCS cap.
    let mut cap_session = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    for idx in 0..rocx_store::MAX_MASTER_SUBDOCS {
        let p = format!("ch_{idx}.docx");
        exec(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": p }),
        )
        .unwrap();
    }
    assert!(
        exec(
            &mut cap_session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch_64.docx" })
        )
        .is_err()
    );

    // Aggregate > 64 MiB payload cap test via 60 chapters x ~1.15 MiB.
    assert_aggregate_payload_cap(&dir);
    let _ = std::fs::remove_dir_all(&dir);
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

#[test]
fn master_compile_book_rejects_zip_bomb_during_inflation_under_aggregate_cap() {
    let dir = temp_master_dir("zip_inflation_cap");
    let ch1_path = dir.join("ch1_big.docx");
    let ch2_path = dir.join("ch2_big.docx");

    // Build ~35.2 MiB uncompressed chapter that compresses to ~5.5 MiB (ratio ~6.4 <= 100),
    // so each chapter individually opens cleanly under ResourceLimits::DEFAULT.
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut block = String::with_capacity(32 * 1024);
    for _ in 0..(8 * 1024 / 8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        for shift in [0, 8, 16, 24, 32, 40, 48, 56] {
            let ch = (b'A' + (((seed >> shift) as u8) % 26)) as char;
            block.push(ch);
        }
    }
    block.extend(std::iter::repeat_n('A', 24 * 1024));

    let mut big_text = String::with_capacity(block.len() * 1100);
    for _ in 0..1100 {
        big_text.push_str(&block);
    }
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{big_text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let zip_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    assert!(
        zip_bytes.len() < 20 * 1024 * 1024,
        "compressed zip must remain well under 64 MiB"
    );
    // Verify single chapter inflates cleanly under default limits.
    let _ = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT)
        .expect("individual chapter inflates cleanly");

    std::fs::write(&ch1_path, &zip_bytes).unwrap();
    std::fs::write(&ch2_path, &zip_bytes).unwrap();

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut sess = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut sess,
        "file.saveAs",
        json!({ "path": dir.join("master.docx").to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1_big.docx" }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2_big.docx" }),
    )
    .unwrap();

    let err = exec(&mut sess, "master.compileBook", json!({})).unwrap_err();
    assert!(
        matches!(
            err,
            CommandError::PayloadTooLarge(ref msg)
                if msg.contains("max_package_bytes") || msg.contains("max_part_bytes")
        ),
        "expected OoxmlPackage::from_bytes to reject during ZIP inflation within clamped remaining budget, got: {err:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn master_compile_book_output_path_succeeds_under_protection_and_tracking() {
    use rocx_store::{
        DocumentProtectionEdit, LifecycleOp, StoreRejection, TransactionOptions,
        package_has_subdocs,
    };
    let dir = temp_master_dir("protected_export");
    let ch1_path = dir.join("ch1.docx");
    write_chapter_docx(&ch1_path, "Protected Export Chapter");

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut sess = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut sess,
        "edit.insertText",
        json!({ "text": "Cover Lead" }),
    )
    .unwrap();
    exec(&mut sess, "insert.pageField", json!({ "kind": "page" })).unwrap();
    exec(
        &mut sess,
        "file.saveAs",
        json!({ "path": dir.join("master.docx").to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut sess,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    let modes: [(&str, Option<DocumentProtectionEdit>, bool, bool); 5] = [
        (
            "readonly",
            Some(DocumentProtectionEdit::ReadOnly),
            false,
            true,
        ),
        (
            "comments",
            Some(DocumentProtectionEdit::Comments),
            false,
            true,
        ),
        ("forms", Some(DocumentProtectionEdit::Forms), false, true),
        (
            "tracked_prot",
            Some(DocumentProtectionEdit::TrackedChanges),
            true,
            false,
        ),
        ("track_only", None, true, false),
    ];

    for (label, prot_edit, track_on, expect_doc_prot) in modes {
        // Reset protection & tracking on master before configuring mode.
        sess.apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
        sess.transact_story(
            StoryScope::Body,
            vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
            TransactionOptions::interactive(),
        )
        .unwrap();

        if track_on {
            sess.transact_story(
                StoryScope::Body,
                vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: true }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        }
        if let Some(edit) = prot_edit {
            sess.apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        }

        let out_path = dir.join(format!("out_{label}.docx"));
        let outcome = exec(
            &mut sess,
            "master.compileBook",
            json!({ "outputPath": out_path.to_string_lossy() }),
        )
        .unwrap_or_else(|e| panic!("outputPath compileBook failed under {label}: {e:?}"));
        assert!(
            !outcome.changed,
            "{label}: outputPath export must not mutate master"
        );
        assert_eq!(outcome.data["replacedActiveDocument"], json!(false));
        assert!(out_path.exists(), "{label}: exported book must exist");

        let out_bytes = std::fs::read(&out_path).unwrap();
        let (exported_pkg, _) =
            OoxmlPackage::from_bytes(&out_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!package_has_subdocs(&exported_pkg));
        assert_eq!(
            exec(&mut sess, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(1),
            "{label}: master must retain subdocument link"
        );

        // In-place compileBook (no outputPath) and invalid/non-export payloads must still reject
        // with protection/tracking errors rather than BadRequest/SandboxViolation.
        let reject_payloads = [
            json!({}),
            json!({ "outputPath": null }),
            json!({ "outputPath": "" }),
            json!({ "outputPath": "   " }),
            json!({ "outputPath": 123 }),
            json!({ "outputPath": out_path.to_string_lossy(), "extra": 1 }),
            json!({
                "outputPath": out_path.to_string_lossy(),
                "insertChapterSectionBreaks": "bad"
            }),
        ];
        for payload in reject_payloads {
            let err = exec(&mut sess, "master.compileBook", payload.clone()).unwrap_err();
            if expect_doc_prot {
                assert!(
                    matches!(
                        err,
                        CommandError::Rejected(StoreRejection::DocumentProtected)
                    ),
                    "{label}: payload {payload} expected DocumentProtected, got {err:?}"
                );
            } else {
                assert!(
                    matches!(
                        err,
                        CommandError::Rejected(StoreRejection::TrackedChangesUnsupported)
                    ),
                    "{label}: payload {payload} expected TrackedChangesUnsupported, got {err:?}"
                );
            }
        }
    }

    // On an unlocked/untracked master, empty/whitespace outputPath is BadRequest,
    // while `"outputPath": null` performs an in-place compile.
    sess.apply_lifecycle_op(
        &LifecycleOp::SetDocumentProtection {
            edit: DocumentProtectionEdit::None,
            enforced: false,
            formatting_restrictions: None,
        },
        TransactionOptions::interactive(),
    )
    .unwrap();
    sess.transact_story(
        StoryScope::Body,
        vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
        TransactionOptions::interactive(),
    )
    .unwrap();
    assert!(matches!(
        exec(&mut sess, "master.compileBook", json!({ "outputPath": "" })).unwrap_err(),
        CommandError::BadRequest(_)
    ));
    assert!(matches!(
        exec(
            &mut sess,
            "master.compileBook",
            json!({ "outputPath": "   " })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));
    let null_out = exec(
        &mut sess,
        "master.compileBook",
        json!({ "outputPath": null }),
    )
    .unwrap();
    assert_eq!(null_out.data["replacedActiveDocument"], json!(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn convert_text_to_table_rejects_selection_spanning_subdoc() {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{}" Target="ch1.docx" TargetMode="External"/></Relationships>"#,
        rocx_store::REL_TYPE_SUBDOCUMENT
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}" ><w:body>
                <w:p><w:r><w:t>A,B</w:t></w:r></w:p>
                <w:subDoc r:id="rIdSub1"/>
                <w:p><w:r><w:t>C,D</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#,
        rocx_store::RELS_NS
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    let paras = session.store().body().index().paragraphs().to_vec();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: paras[1],
                    utf16_offset: 3,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let err = exec(
        &mut session,
        "table.convertTextToTable",
        json!({ "separator": "comma" }),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CommandError::Rejected(rocx_store::StoreRejection::InvalidOperation(_))
    ));
}

#[test]
fn master_document_nested_relative_subdoc_and_junction_canonicalization() {
    let dir = temp_master_dir("nested_rel_subdoc");
    let chapters_dir = dir.join("chapters");
    let outside_dir = temp_master_dir("nested_rel_outside");
    std::fs::create_dir_all(&chapters_dir).unwrap();
    let nested_ch = chapters_dir.join("ch1.docx");
    let outside_ch = outside_dir.join("secret.docx");
    let master_path = dir.join("master.docx");
    let out_book = dir.join("compiled.docx");
    write_chapter_docx(&nested_ch, "Nested Chapter Body");
    write_chapter_docx(&outside_ch, "Outside Secret Body");

    let junc_dir = dir.join("junc_out");
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_dir.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_dir, &junc_dir).unwrap();
    }

    let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
    let mut session = EditorSession::new_blank(crate::SessionConfig {
        sandbox,
        ..crate::SessionConfig::default()
    })
    .unwrap();
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Verify canonicalized relative path uses native separators and rejects empty/./leading-slash segments.
    let resolved_nested =
        super::resolve_subdoc_candidate_path(&session, "chapters/ch1.docx").unwrap();
    #[cfg(windows)]
    assert!(
        !resolved_nested.to_string_lossy().contains('/'),
        "Windows verbatim path must not contain forward slashes: {}",
        resolved_nested.display()
    );
    let resolved_curdir =
        super::resolve_subdoc_candidate_path(&session, "chapters/./ch1.docx").unwrap();
    assert_eq!(resolved_curdir, resolved_nested);
    for bad_rel in [
        "chapters//ch1.docx",
        "\\ch1.docx",
        "/ch1.docx",
        "C:ch1.docx",
    ] {
        assert!(
            super::resolve_subdoc_candidate_path(&session, bad_rel).is_err(),
            "malformed relative subdoc `{bad_rel}` must be rejected"
        );
    }

    let ins = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "chapters/ch1.docx" }),
    )
    .unwrap();
    let rel_id = ins.data["relId"].as_str().unwrap().to_owned();
    let compiled = exec(
        &mut session,
        "master.compileBook",
        json!({ "outputPath": out_book.to_string_lossy() }),
    )
    .expect("nested relative chapters/ch1.docx compileBook must succeed in confined sandbox");
    assert_eq!(compiled.data["chapterCount"], json!(1));
    assert!(out_book.exists());

    exec(
        &mut session,
        "master.unlinkSubDocument",
        json!({ "relId": rel_id }),
    )
    .expect("nested relative chapters/ch1.docx unlinkSubDocument must succeed");

    // Junction path must fail via junction canonicalization escape check (not ERROR_INVALID_NAME).
    let junc_ins = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "junc_out/secret.docx" }),
    )
    .unwrap();
    let junc_rel = junc_ins.data["relId"].as_str().unwrap().to_owned();
    let junc_err = exec(&mut session, "master.compileBook", json!({})).unwrap_err();
    assert!(
        matches!(&junc_err, CommandError::SandboxViolation(msg) if msg.contains("outside confined read roots")),
        "expected junction canonicalization escape rejection, got {junc_err:?}"
    );
    exec(
        &mut session,
        "master.removeSubDocument",
        json!({ "relId": junc_rel }),
    )
    .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn citation_switch_before_tag_and_bibliographies_gallery_parity() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Lead keyword </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \l 1033 Alpha19 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                        <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \p &quot;4&quot; \l 1033 \t Beta20 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="201"/><w:docPartObj><w:docPartGallery w:val="Bibliographies"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Works Cited</w:t></w:r></w:p>
                            <w:p><w:r><w:t>keyword stale entry</w:t></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="202"/></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>keyword empty bib</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    for (tag, last, title, year) in [
        ("Beta20", "Beta", "Second Paper", "2020"),
        ("Alpha19", "Alpha", "First Paper", "2019"),
    ] {
        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": tag,
                "sourceType": "Book",
                "title": title,
                "authors": [{ "first": "A", "last": last }],
                "year": year,
            }),
        )
        .unwrap();
    }
    exec(
        &mut session,
        "bibliography.setStyle",
        json!({ "style": "ieee" }),
    )
    .unwrap();

    let dir = temp_master_dir("conc_bib_plural");
    let conc_path = dir.join("conc.txt");
    std::fs::write(&conc_path, "keyword\tIndex:Keyword\n").unwrap();
    let conc_res = exec(
        &mut session,
        "index.applyConcordance",
        json!({ "path": conc_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(
        conc_res.data["markedCount"],
        json!(1),
        "concordance must mark body intro once and skip both Bibliographies gallery SDT and BIBLIOGRAPHY-instr SDT"
    );

    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let body_sdts: Vec<_> = session.package().main_part().root.children[0]
        .as_element()
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("sdt"))
        .map(|e| e.id)
        .collect();
    let plural_texts =
        extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
    assert!(
        plural_texts
            .iter()
            .any(|t| t.starts_with("[1]") && t.contains("First Paper")),
        "Bibliographies gallery SDT must update via fields.updateAll: {plural_texts:?}"
    );
    assert!(
        plural_texts
            .iter()
            .any(|t| t.starts_with("[2]") && t.contains("Second Paper")),
        "Bibliographies gallery SDT must order cited sources [1],[2]: {plural_texts:?}"
    );

    // Verify bibliography.updateBibliography also handles docPartGallery="Bibliographies".
    exec(
        &mut session,
        "bibliography.upsertSource",
        json!({
            "tag": "Alpha19",
            "sourceType": "Book",
            "title": "First Paper Rev2",
            "authors": [{ "first": "A", "last": "Alpha" }],
            "year": "2019",
        }),
    )
    .unwrap();
    let bib_upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
    assert!(bib_upd.data["updatedCount"].as_u64().unwrap_or(0) >= 1);
    let plural_texts2 =
        extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
    assert!(
        plural_texts2.iter().any(|t| t.contains("First Paper Rev2")),
        "bibliography.updateBibliography must update Bibliographies gallery SDT: {plural_texts2:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fields_update_all_skips_locked_revision_and_forms_protected_targets_while_updating_unlocked() {
    let rels_ns = rocx_store::RELS_NS;
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}">
                <w:body>
                    <w:p>
                        <w:bookmarkStart w:id="10" w:name="TargetBm"/><w:r><w:t>Fresh Target</w:t></w:r><w:bookmarkEnd w:id="10"/>
                        <w:r><w:xe w:val="Alpha"/></w:r>
                    </w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec1StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*2 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="301"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Sec1StaleToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:pPr><w:sectPr/></w:pPr></w:p>

                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Sec2 Heading</w:t></w:r></w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec2StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:p>
                        <w:sdt>
                            <w:sdtPr><w:id w:val="302"/><w:lock w:val="contentLocked"/></w:sdtPr>
                            <w:sdtContent><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>LockedInlineRef</w:t></w:r></w:fldSimple></w:sdtContent>
                        </w:sdt>
                        <w:ins w:id="88" w:author="Ed" w:date="2026-01-01T00:00:00Z">
                            <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>RevInlineRef</w:t></w:r></w:fldSimple>
                        </w:ins>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*3 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:sdt><w:sdtPr><w:id w:val="303"/><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent><w:r><w:t>9</w:t></w:r></w:sdtContent></w:sdt><w:fldSimple w:instr=" =A1*4 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="304"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="305"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="306"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:ins w:id="89" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>RevIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="307"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>HdrFormsProtected</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_HEADER
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_HEADER
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let part_id = session.package().main_part_id().clone();
    // Place selection inside unprotected Section 2 (`Sec2 Heading`).
    let sec2_p = session
        .store()
        .body()
        .index()
        .paragraphs()
        .iter()
        .copied()
        .find(|&pid| {
            rocx_store::ops::find_element_in_part(session.package().main_part(), pid)
                .is_some_and(|e| super::project_final_paragraph_text(e) == "Sec2 Heading")
        })
        .unwrap();
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: sec2_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();

    exec(&mut session, "fields.updateAll", json!({})).expect(
        "fields.updateAll must skip locked/revision/Forms targets and update unlocked Sec2",
    );

    let body_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    // Sec1 (Forms-protected) stayed untouched.
    assert!(body_xml.contains("Sec1StaleRef"));
    assert!(body_xml.contains("Sec1StaleToc"));
    // Sec2 locked/revision targets stayed untouched.
    assert!(body_xml.contains("LockedInlineRef"));
    assert!(body_xml.contains("RevInlineRef"));
    assert!(body_xml.contains("LockedToc"));
    assert!(body_xml.contains("RevIndex"));
    // Sec2 unlocked targets updated!
    assert!(!body_xml.contains("Sec2StaleRef"));
    assert!(body_xml.contains("Fresh Target"));
    assert!(!body_xml.contains("UnlockedToc"));
    assert!(!body_xml.contains("UnlockedIndex"));
    assert!(body_xml.contains(">21<"));
    // Header (Forms-protected) stayed untouched.
    let hdr_part = super::story_part(
        session.package(),
        &StoryScope::HeaderFooter {
            rel_id: "r3".to_owned(),
        },
    )
    .unwrap();
    let hdr_xml = String::from_utf8(rocx_store::serialize_ooxml_part(hdr_part).unwrap()).unwrap();
    assert!(hdr_xml.contains("HdrFormsProtected"));
}

#[test]
fn cross_story_update_all_and_insert_cross_reference_commit_atomically() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Unbookmarked Heading</w:t></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="BmA"/><w:r><w:t>ValueA</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleBody</w:t></w:r></w:fldSimple></w:p>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/></w:sectPr>
                </w:body>
            </w:document>"#,
        rocx_store::RELS_NS
    );
    let hdr = format!(
        r#"<w:hdr xmlns:w="{WML_NS}">
                <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleHdr</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:ins w:id="7" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:t>RevHdr</w:t></w:r></w:ins></w:p>
            </w:hdr>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_HEADER
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_HEADER
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), hdr.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    let body_heading_id = session.store().body().index().paragraphs()[0];
    let hdr_scope = StoryScope::HeaderFooter {
        rel_id: "r3".to_owned(),
    };
    let (hdr_part_id, hdr_part) = super::story_part_and_id(session.package(), &hdr_scope).unwrap();
    let hdr_paras: Vec<_> = hdr_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
        .map(|e| e.id)
        .collect();
    let hdr_editable_p = hdr_paras[0];
    let hdr_rev_p = hdr_paras[1];

    // 1. Cross-story insert.crossReference from revision-marked Header paragraph to unbookmarked Body heading:
    // must fail AND roll back Body bookmark creation atomically!
    session
        .set_selection(DocumentSelection::collapsed(
            hdr_scope.clone(),
            CaretPosition {
                part_id: hdr_part_id.clone(),
                paragraph_id: hdr_rev_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let pkg_before_fail = session.package().clone();
    let rev_before_fail = session.store().revision();
    assert!(
        exec(
            &mut session,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
        )
        .is_err()
    );
    assert_eq!(
        session.package(),
        &pkg_before_fail,
        "failed cross-story insert.crossReference must NOT leave orphaned bookmark in Body"
    );
    assert_eq!(session.store().revision(), rev_before_fail);
    assert!(session.undo().is_none());

    // 2. Valid cross-story insert.crossReference from editable Header paragraph undoes atomically in one step.
    session
        .set_selection(DocumentSelection::collapsed(
            hdr_scope.clone(),
            CaretPosition {
                part_id: hdr_part_id,
                paragraph_id: hdr_editable_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
    exec(
        &mut session,
        "insert.crossReference",
        json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
    )
    .expect("valid cross-story insert.crossReference");
    assert!(
        session.store().body().index().bookmarks().len() > 1,
        "Body must receive _Ref bookmark"
    );
    session.undo().expect("single atomic undo");
    assert_eq!(
        session.package(),
        &pkg_before_fail,
        "single undo must revert both Header field and Body bookmark"
    );

    // 3. Cross-story fields.updateAll updates both Body and Header and undoes atomically in one step.
    exec(&mut session, "fields.updateAll", json!({})).expect("cross-story fields.updateAll");
    let body_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap())
            .unwrap();
    let hdr_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(super::story_part(session.package(), &hdr_scope).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(!body_xml.contains("StaleBody"));
    assert!(!hdr_xml.contains("StaleHdr"));
    session.undo().expect("single atomic undo for updateAll");
    assert_eq!(session.package(), &pkg_before_fail);
    session.redo().expect("single atomic redo for updateAll");
    let hdr_xml_redo = String::from_utf8(
        rocx_store::serialize_ooxml_part(super::story_part(session.package(), &hdr_scope).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(!hdr_xml_redo.contains("StaleHdr"));

    // 4. Direct multi-story failure in commit_per_story_field_ops rolls back Body completely.
    session.undo().expect("undo back to initial");
    let pkg_before_partial = session.package().clone();
    let rev_before_partial = session.store().revision();
    let body_fld_id = session.store().body().index().paragraphs()[2];
    let body_fld_node =
        rocx_store::ops::find_element_in_part(session.package().main_part(), body_fld_id)
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == rocx_store::NodeKind::FldSimple)
            .unwrap()
            .id;
    let fail_err = super::commit_per_story_field_ops(
        &mut session,
        vec![
            (
                StoryScope::Body,
                vec![rocx_store::TreeDocOp::SetFieldResult {
                    field_start_id: body_fld_node,
                    result: "ShouldRollBack".to_owned(),
                }],
            ),
            (
                hdr_scope,
                vec![rocx_store::TreeDocOp::SetFieldResult {
                    field_start_id: rocx_contracts::NodeId(999_999),
                    result: "Nope".to_owned(),
                }],
            ),
        ],
    )
    .unwrap_err();
    assert!(matches!(
        fail_err,
        CommandError::Rejected(rocx_store::StoreRejection::NodeNotFound)
    ));
    assert_eq!(
        session.package(),
        &pkg_before_partial,
        "failed multi-story field commit must roll back Body mutation atomically"
    );
    assert_eq!(session.store().revision(), rev_before_partial);
    assert!(session.undo().is_none());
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

#[test]
fn image_effects_and_compress_commands_round_trip_and_skip_svg() {
    use base64::Engine as _;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png1 = make_test_noisy_png(240, 240, 1);
    let png2 = make_test_noisy_png(240, 240, 7);
    let svg_bytes =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="blue"/></svg>"#;

    let insert_img = |s: &mut EditorSession, bytes: &[u8], ct: &str| {
        exec(
            s,
            "image.insert",
            json!({
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
                "contentType": ct,
                "widthEmu": 914_400,
                "heightEmu": 914_400,
            }),
        )
        .unwrap()
        .data["drawingId"]
            .as_u64()
            .unwrap()
    };
    let d1 = insert_img(&mut session, &png1, "image/png");
    let _d2 = insert_img(&mut session, &png2, "image/png");
    let d_svg = insert_img(&mut session, svg_bytes, "image/svg+xml");

    verify_effects_round_trip(&mut session, d1);

    let svg_out = exec(
        &mut session,
        "image.compress",
        json!({ "drawingId": d_svg, "preset": "email96" }),
    )
    .expect("skip svg compress");
    assert!(!svg_out.changed);
    assert_eq!(svg_out.data["compressedCount"].as_u64(), Some(0));
    assert_eq!(svg_out.data["skippedSvgCount"].as_u64(), Some(1));

    let pkg_before_compress = session.package().clone();
    let comp_out = exec(
        &mut session,
        "image.compress",
        json!({
            "drawingId": d1,
            "preset": "email96",
            "jpegQuality": 75,
            "format": "jpeg",
            "deleteCroppedAreas": true,
            "applyToAll": true,
        }),
    )
    .expect("compress all");
    assert!(comp_out.changed);
    assert_eq!(comp_out.data["compressedCount"].as_u64(), Some(2));
    assert_eq!(comp_out.data["skippedSvgCount"].as_u64(), Some(1));
    assert!(comp_out.data["savedBytes"].as_u64().unwrap() > 0);
    assert_ne!(session.package(), &pkg_before_compress);

    session.undo().expect("atomic undo of multi-image compress");
    assert_eq!(session.package(), &pkg_before_compress);
}

#[test]
fn image_insert_and_compress_jxl_with_selectable_rates_and_undo() {
    use base64::Engine as _;
    use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

    use crate::{ImageCompressPlanOptions, preview_image_compression};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_src = make_test_noisy_png(256, 256, 13);

    // Insert a real JXL image (compressed from PNG) and confirm image.insert probes it cleanly.
    let jxl_seed = rocx_paint_ir::compress_raster_image(
        &png_src,
        &rocx_paint_ir::ImageCompressionOptions {
            target_ppi: None,
            format: ImageCompressionFormat::Jxl,
            jxl_quality: Some(80),
            ..rocx_paint_ir::ImageCompressionOptions::default()
        },
    )
    .expect("encode seed jxl");
    let jxl_insert = exec(
        &mut session,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&jxl_seed.bytes),
            "contentType": "image/jxl",
        }),
    )
    .expect("insert jxl image without explicit emu");
    assert!(jxl_insert.changed);
    assert!(
        session
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().ends_with(".jxl"))
    );

    // Compress a PNG drawing to JXL with selectable compression rates.
    let mut s_rates = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let d_png = exec(
        &mut s_rates,
        "image.insert",
        json!({
            "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&png_src),
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
        }),
    )
    .expect("insert png")
    .data["drawingId"]
        .as_u64()
        .unwrap();

    let preview_compact = preview_image_compression(
        &s_rates,
        ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Print220,
            custom_ppi: None,
            jpeg_quality: 85,
            jxl_quality: Some(45),
            format: ImageCompressionFormat::Jxl,
            delete_cropped_areas: false,
            apply_to_all: true,
        },
    )
    .expect("preview jxl 45");
    let preview_high = preview_image_compression(
        &s_rates,
        ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Print220,
            custom_ppi: None,
            jpeg_quality: 85,
            jxl_quality: Some(90),
            format: ImageCompressionFormat::Jxl,
            delete_cropped_areas: false,
            apply_to_all: true,
        },
    )
    .expect("preview jxl 90");
    assert_eq!(preview_compact.target_count, 1);
    assert_eq!(preview_high.target_count, 1);
    assert!(
        preview_compact.compressed_bytes < preview_high.compressed_bytes,
        "compact JXL ({}) should be smaller than high-quality JXL ({})",
        preview_compact.compressed_bytes,
        preview_high.compressed_bytes
    );

    // Conflicting jxlLossless + jxlQuality < 100 must be rejected.
    assert!(
        exec(
            &mut s_rates,
            "image.compress",
            json!({
                "drawingId": d_png,
                "format": "jxl",
                "jxlLossless": true,
                "jxlQuality": 70,
            }),
        )
        .is_err()
    );

    // Execute JXL compression at rate 55 and verify parity with preview + undo.
    let pkg_before = s_rates.package().clone();
    let comp = exec(
        &mut s_rates,
        "image.compress",
        json!({
            "drawingId": d_png,
            "preset": "print220",
            "format": "jxl",
            "jxlQuality": 55,
        }),
    )
    .expect("compress png to jxl");
    assert!(comp.changed);
    assert_eq!(comp.data["compressedCount"].as_u64(), Some(1));
    let jxl_part = s_rates
        .package()
        .raw_parts()
        .keys()
        .find(|id| id.as_str().ends_with(".jxl"))
        .cloned()
        .expect("compressed .jxl media part");
    assert_eq!(
        s_rates.package().content_types().resolve(jxl_part.as_str()),
        Some("image/jxl")
    );

    s_rates.undo().expect("undo jxl compression");
    assert_eq!(s_rates.package(), &pkg_before);

    // Lossless JXL mode (jxlLossless: true) is accepted cleanly.
    let lossless = exec(
        &mut s_rates,
        "image.compress",
        json!({
            "drawingId": d_png,
            "preset": "print220",
            "format": "jxl",
            "jxlLossless": true,
        }),
    )
    .expect("lossless jxl compress command executes cleanly");
    assert!(lossless.data["compressedCount"].as_u64().is_some());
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

#[test]
fn compress_apply_to_all_and_preview_skip_locked_tracked_and_forms_protected_drawings() {
    let png_big = make_test_noisy_png(240, 240, 11);
    verify_sdt_and_tracked_skip(&png_big);
    verify_forms_protection_skip(&png_big);
}

#[test]
fn shape_and_linked_textbox_commands_round_trip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    let shp_out = exec(
        &mut session,
        "insert.shape",
        json!({
            "preset": "star5",
            "widthEmu": 1_828_800,
            "heightEmu": 914_400,
            "fillHex": "336699",
            "strokeHex": "112233",
            "strokeWidthEmu": 12_700,
            "strokeDash": "dash",
        }),
    )
    .expect("insert.shape");
    let shape_id = shp_out.data["drawingId"].as_u64().expect("shape id");

    exec(
        &mut session,
        "shape.style",
        json!({
            "drawingId": shape_id,
            "preset": "heart",
            "fillHex": "FF5500",
            "strokeDash": "dashDot",
            "verticalAnchor": "ctr",
        }),
    )
    .expect("shape.style");
    let insp0 = exec(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": shape_id }),
    )
    .expect("shape.inspect");
    assert_eq!(insp0.data["preset"].as_str(), Some("heart"));
    assert_eq!(insp0.data["fillHex"].as_str(), Some("FF5500"));
    assert_eq!(insp0.data["strokeDash"].as_str(), Some("dashDot"));

    let tb1_out = exec(
        &mut session,
        "insert.textBox",
        json!({
            "widthEmu": 1_828_800,
            "heightEmu": 457_200,
            "text": "Initial box text",
        }),
    )
    .expect("insert.textBox 1");
    let tb1_id = tb1_out.data["drawingId"].as_u64().expect("tb1 id");

    let tb2_out = exec(
        &mut session,
        "insert.textBox",
        json!({
            "widthEmu": 1_143_000,
            "heightEmu": 1_828_800,
        }),
    )
    .expect("insert.textBox 2");
    let tb2_id = tb2_out.data["drawingId"].as_u64().expect("tb2 id");

    exec(
            &mut session,
            "shape.setText",
            json!({
                "drawingId": tb1_id,
                "text": "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen",
            }),
        )
        .expect("shape.setText");

    let link_out = exec(
        &mut session,
        "shape.linkTextBox",
        json!({
            "sourceDrawingId": tb1_id,
            "targetDrawingId": tb2_id,
        }),
    )
    .expect("shape.linkTextBox");
    assert!(link_out.changed);

    let insp1 = exec(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": tb1_id }),
    )
    .expect("inspect tb1");
    let insp2 = exec(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": tb2_id }),
    )
    .expect("inspect tb2");
    assert!(insp1.data["linkedTxbxId"].as_u64().is_some());
    assert_eq!(insp1.data["linkedTxbxSeq"].as_u64(), Some(0));
    assert_eq!(insp2.data["linkedTxbxId"], insp1.data["linkedTxbxId"]);
    assert_eq!(insp2.data["linkedTxbxSeq"].as_u64(), Some(1));

    exec(
        &mut session,
        "shape.unlinkTextBox",
        json!({ "drawingId": tb2_id }),
    )
    .expect("shape.unlinkTextBox");
    let insp2_after = exec(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": tb2_id }),
    )
    .expect("inspect tb2 after unlink");
    assert!(insp2_after.data["linkedTxbxId"].is_null());

    session.undo().expect("undo unlink");
    let insp2_undo = exec(
        &mut session,
        "shape.inspect",
        json!({ "drawingId": tb2_id }),
    )
    .expect("inspect tb2 after undo");
    assert_eq!(insp2_undo.data["linkedTxbxSeq"].as_u64(), Some(1));
}

#[test]
fn smartart_commands_and_dialog_tree_ops_round_trip() {
    use crate::slots::{CLASSIC_MENUS, RIBBON_TABS, execute_slot};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // Insert -> Illustrations Ribbon group and Classic Insert menu expose insert.smartArt.
    let insert_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "insert")
        .expect("insert tab");
    let illustrations = insert_tab
        .groups
        .iter()
        .find(|g| g.id == "insert.illustrations")
        .expect("insert.illustrations");
    assert!(illustrations.slots.contains(&"insert.smartArt"));
    let insert_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "insert")
        .expect("classic insert menu");
    assert!(
        insert_menu
            .items
            .iter()
            .any(|item| matches!(item, crate::slots::ClassicMenuItem::Slot("insert.smartArt")))
    );

    let inserted = execute_slot(
        &mut session,
        "insert.smartArt",
        Some(json!({
            "layout": "basicProcess",
            "palette": "accent2",
            "nodes": [
                { "id": "n1", "label": "Draft", "children": [] },
                { "id": "n2", "label": "Review", "children": [] }
            ]
        })),
    )
    .expect("insert.smartArt");
    let did = inserted.data["drawingId"].as_u64().expect("drawingId");
    assert_eq!(inserted.data["layout"].as_str(), Some("basicProcess"));
    assert_eq!(inserted.data["palette"].as_str(), Some("accent2"));

    let updated = exec(
        &mut session,
        "smartArt.update",
        json!({
            "drawingId": did,
            "layout": "hierarchy",
            "palette": "colorful",
            "nodes": [
                {
                    "id": "root",
                    "label": "Director",
                    "children": [
                        { "id": "c1", "label": "Team A", "children": [] }
                    ]
                }
            ]
        }),
    )
    .expect("smartArt.update");
    assert_eq!(updated.data["layout"].as_str(), Some("hierarchy"));

    let inspected = exec(
        &mut session,
        "smartArt.inspect",
        json!({ "drawingId": did }),
    )
    .expect("smartArt.inspect");
    assert!(!inspected.changed);
    assert_eq!(inspected.data["palette"].as_str(), Some("colorful"));
    assert_eq!(
        inspected.data["nodes"][0]["children"][0]["label"].as_str(),
        Some("Team A")
    );

    let org_updated = exec(
        &mut session,
        "smartArt.update",
        json!({
            "drawingId": did,
            "layout": "orgChart",
            "nodes": [
                {
                    "id": "ceo",
                    "label": "CEO",
                    "children": [
                        { "id": "ea", "label": "Advisor", "role": "assistant", "children": [] },
                        { "id": "vp", "label": "VP", "role": "subordinate", "children": [] }
                    ]
                }
            ]
        }),
    )
    .expect("smartArt.update orgChart");
    assert_eq!(org_updated.data["layout"].as_str(), Some("orgChart"));
    assert_eq!(
        org_updated.data["nodes"][0]["children"][0]["role"].as_str(),
        Some("assistant")
    );
    assert!(
        org_updated.data["nodes"][0]["children"][1]
            .get("role")
            .is_none()
    );

    for layout_id in [
        "radialVenn",
        "chevronProcess",
        "pictureAccentList",
        "verticalTimeline",
    ] {
        let res = exec(
            &mut session,
            "smartArt.update",
            json!({ "drawingId": did, "layout": layout_id }),
        )
        .expect("update new layout");
        assert_eq!(res.data["layout"].as_str(), Some(layout_id));
    }
}

#[test]
fn latex_omml_layout_and_equation_commands_round_trip() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    let inserted = exec(
        &mut session,
        "insert.equation",
        json!({
            "latex": r"\binom{n}{k} + \begin{cases} x & x \geq 0 \\ -x & x < 0 \end{cases}",
            "display": true
        }),
    )
    .expect("insert.equation with latex");
    assert!(inserted.changed);
    let eq_id = inserted.data["equationId"].as_u64().expect("equationId");

    // Layout the document containing \binom and cases cleanly.
    let reg = std::sync::Arc::new(rocx_fonts::FontRegistry::new(
        rocx_fonts::DiscoveryMode::BundledOnly,
    ));
    let measurer = rocx_fonts::ShapedTextMeasurer::new(reg);
    let laid = rocx_layout::layout_document_full(
        session.package(),
        &measurer,
        None,
        &rocx_layout::LayoutOptions::default(),
    )
    .expect("layout document with latex equation");
    assert!(!laid.pages.is_empty());

    let inspected = exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    )
    .expect("equation.inspect");
    assert!(!inspected.changed);
    assert_eq!(inspected.data["equationId"].as_u64(), Some(eq_id));
    assert_eq!(inspected.data["display"].as_bool(), Some(true));
    let latex = inspected.data["latex"].as_str().expect("latex string");
    assert!(latex.contains(r"\binom{n}{k}"), "latex was `{latex}`");
    assert!(latex.contains(r"\begin{cases}"), "latex was `{latex}`");
    let omml_xml = inspected.data["ommlXml"].as_str().expect("ommlXml");
    assert!(omml_xml.contains("<m:oMathPara"));

    let updated = exec(
        &mut session,
        "equation.update",
        json!({
            "equationId": eq_id,
            "latex": r"\frac{a}{b}",
            "display": false
        }),
    )
    .expect("equation.update");
    assert!(updated.changed);
    assert_eq!(updated.data["equationId"].as_u64(), Some(eq_id));
    assert_eq!(updated.data["display"].as_bool(), Some(false));
    assert_eq!(updated.data["latex"].as_str(), Some(r"\frac{a}{b}"));

    let inspected_after = exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    )
    .expect("equation.inspect after update");
    assert_eq!(inspected_after.data["display"].as_bool(), Some(false));
    assert_eq!(inspected_after.data["latex"].as_str(), Some(r"\frac{a}{b}"));

    // Undo restores the original display equation atomically.
    exec(&mut session, "edit.undo", json!({})).expect("undo equation.update");
    let after_undo = exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    )
    .expect("equation.inspect after undo");
    assert_eq!(after_undo.data["display"].as_bool(), Some(true));
    assert!(
        after_undo.data["latex"]
            .as_str()
            .is_some_and(|s| s.contains(r"\binom{n}{k}"))
    );

    // Selection fallback when equationId omitted, plus linearText update & validation gates.
    let inferred_inspect = exec(&mut session, "equation.inspect", json!({}))
        .expect("equation.inspect selection fallback");
    assert_eq!(inferred_inspect.data["equationId"].as_u64(), Some(eq_id));

    let lin_updated = exec(
        &mut session,
        "equation.update",
        json!({ "linearText": "E=mc^2" }),
    )
    .expect("equation.update linearText");
    assert_eq!(lin_updated.data["display"].as_bool(), Some(false));
    assert_eq!(lin_updated.data["latex"].as_str(), Some("E=mc^2"));

    assert!(
        exec(
            &mut session,
            "insert.equation",
            json!({ "latex": "x", "linearText": "x" }),
        )
        .is_err()
    );
    assert!(
        exec(
            &mut session,
            "equation.update",
            json!({ "equationId": eq_id, "latex": r"\begin{matrix} unclosed" }),
        )
        .is_err()
    );
    let p0_id = session.store().body().index().paragraphs()[0].0;
    assert!(
        exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": p0_id }),
        )
        .is_err()
    );
}

#[test]
fn equation_update_inner_omath_promotion_resolves_surviving_id() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    let inserted = exec(
        &mut session,
        "insert.equation",
        json!({ "latex": "x", "display": true }),
    )
    .expect("insert display equation");
    let para_eq_id = inserted.data["equationId"]
        .as_u64()
        .expect("para equationId");

    let para_el =
        super::find_element_in_part(session.package().main_part(), super::NodeId(para_eq_id))
            .expect("oMathPara element");
    assert_eq!(para_el.local_name.as_ref(), "oMathPara");
    let inner_id = para_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "oMath")
        .expect("inner oMath child")
        .id
        .0;

    let updated = exec(
        &mut session,
        "equation.update",
        json!({
            "equationId": inner_id,
            "latex": r"\frac{1}{2}",
            "display": true
        }),
    )
    .expect("equation.update promoting sole inner oMath");
    assert!(updated.changed);
    assert_eq!(updated.data["equationId"].as_u64(), Some(para_eq_id));
    assert_eq!(updated.data["display"].as_bool(), Some(true));
    assert_eq!(updated.data["latex"].as_str(), Some(r"\frac{1}{2}"));

    let inspected = exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": para_eq_id }),
    )
    .expect("equation.inspect surviving oMathPara");
    assert_eq!(inspected.data["equationId"].as_u64(), Some(para_eq_id));
    assert_eq!(inspected.data["display"].as_bool(), Some(true));
    assert_eq!(inspected.data["latex"].as_str(), Some(r"\frac{1}{2}"));

    assert!(
        exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": inner_id }),
        )
        .is_err()
    );
}

#[test]
fn linear_text_equation_commands_preserve_display_placement() {
    let mut session = blank_session();
    let inserted = exec(
        &mut session,
        "insert.equation",
        json!({ "linearText": "E = mc^2", "display": true }),
    )
    .expect("insert linear display equation");
    let eq_id = inserted.data["equationId"].as_u64().expect("equationId");

    let insp = exec(
        &mut session,
        "equation.inspect",
        json!({ "equationId": eq_id }),
    )
    .expect("inspect linear display equation");
    assert_eq!(insp.data["display"].as_bool(), Some(true));

    let updated = exec(
        &mut session,
        "equation.update",
        json!({ "equationId": eq_id, "linearText": "x + y = z", "display": false }),
    )
    .expect("update linear inline equation");
    assert_eq!(updated.data["display"].as_bool(), Some(false));

    let promoted = exec(
        &mut session,
        "equation.update",
        json!({ "equationId": eq_id, "linearText": "a^2 + b^2 = c^2", "display": true }),
    )
    .expect("promote linear equation back to display");
    assert_eq!(promoted.data["display"].as_bool(), Some(true));
}

#[test]
fn barcode_svg_parses_offline_and_commands_round_trip() {
    use crate::slots::{CLASSIC_MENUS, RIBBON_TABS, execute_slot, selected_drawing_is_barcode};
    use rocx_paint_ir::images::translate_svg_to_commands;

    let mut session = blank_session();

    // Insert -> Illustrations Ribbon group and Classic Insert menu expose insert.barcode.
    let insert_tab = RIBBON_TABS
        .iter()
        .find(|t| t.id == "insert")
        .expect("insert tab");
    let illustrations = insert_tab
        .groups
        .iter()
        .find(|g| g.id == "insert.illustrations")
        .expect("insert.illustrations");
    assert!(illustrations.slots.contains(&"insert.barcode"));
    let insert_menu = CLASSIC_MENUS
        .iter()
        .find(|m| m.id == "insert")
        .expect("classic insert menu");
    assert!(
        insert_menu
            .items
            .iter()
            .any(|item| matches!(item, crate::slots::ClassicMenuItem::Slot("insert.barcode")))
    );

    let inserted = execute_slot(
        &mut session,
        "insert.barcode",
        Some(json!({
            "symbology": "qrCode",
            "payload": "HELLO",
            "ecLevel": "M",
            "fgHex": "112233",
            "bgHex": "FFFFFF",
            "showHumanText": false,
            "widthEmu": 1_828_800,
            "heightEmu": 1_828_800,
        })),
    )
    .expect("insert.barcode");
    assert!(inserted.changed);
    let did = inserted.data["drawingId"].as_u64().expect("drawingId");
    assert_eq!(inserted.data["symbology"].as_str(), Some("qrCode"));
    assert_eq!(inserted.data["payload"].as_str(), Some("HELLO"));
    assert!(selected_drawing_is_barcode(&session));

    let inspected = exec(&mut session, "barcode.inspect", json!({ "drawingId": did }))
        .expect("barcode.inspect");
    assert!(!inspected.changed);
    assert_eq!(inspected.data["ecLevel"].as_str(), Some("M"));
    assert_eq!(inspected.data["fgHex"].as_str(), Some("112233"));

    // Embedded SVG part parses cleanly offline via translate_svg_to_commands.
    let media1 = rocx_contracts::PartId::new("word/media/image1.svg").unwrap();
    let svg_bytes = session
        .package()
        .raw_part(&media1)
        .expect("embedded barcode SVG");
    let cmds = translate_svg_to_commands(
        svg_bytes,
        kurbo::Rect::new(0.0, 0.0, 144.0, 144.0),
        0.0,
        false,
        false,
    )
    .expect("translate embedded barcode SVG");
    assert!(!cmds.is_empty());

    let updated = exec(
        &mut session,
        "barcode.update",
        json!({
            "drawingId": did,
            "symbology": "ean13",
            "payload": "4006381333931",
            "bgHex": null,
            "showHumanText": true,
            "widthEmu": 2_743_200,
            "heightEmu": 914_400,
        }),
    )
    .expect("barcode.update");
    assert!(updated.changed);
    assert_eq!(updated.data["symbology"].as_str(), Some("ean13"));
    assert_eq!(updated.data["payload"].as_str(), Some("4006381333931"));
    assert!(updated.data["bgHex"].is_null());
    assert_eq!(updated.data["showHumanText"].as_bool(), Some(true));

    // Undo/redo round-trip.
    exec(&mut session, "edit.undo", json!({})).expect("undo barcode.update");
    let after_undo = exec(&mut session, "barcode.inspect", json!({})).expect("inspect undo");
    assert_eq!(after_undo.data["symbology"].as_str(), Some("qrCode"));
    assert_eq!(after_undo.data["payload"].as_str(), Some("HELLO"));
    exec(&mut session, "edit.redo", json!({})).expect("redo barcode.update");
    let after_redo = exec(&mut session, "barcode.inspect", json!({})).expect("inspect redo");
    assert_eq!(after_redo.data["symbology"].as_str(), Some("ean13"));
}

#[test]
fn table_row_col_cell_and_distribute_commands_roundtrip() {
    use rocx_contracts::NodeId;
    use rocx_store::{NodeKind, ops::find_element_in_part};

    let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
    let ins = exec(&mut s, "table.insert", json!({ "rows": 2, "cols": 2 })).unwrap();
    let tbl_id = NodeId(ins.data["tableId"].as_u64().unwrap());
    let tbl = find_element_in_part(s.package().main_part(), tbl_id)
        .unwrap()
        .clone();
    let rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    let row0 = rows[0].id;
    let cell0 = rows[0]
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableCell)
        .unwrap()
        .id;

    exec(
        &mut s,
        "table.advancedProperties",
        json!({
            "tableId": tbl_id.0,
            "autoFit": false,
            "indentTwips": 180,
            "look": { "firstRow": true, "noVBand": true },
            "caption": "Sales"
        }),
    )
    .unwrap();

    exec(
        &mut s,
        "table.rowProperties",
        json!({
            "rowIds": [row0.0],
            "heightPt": 24.0,
            "rule": "exact",
            "cantSplit": true,
            "isHeader": true,
            "rowAlignment": "center",
            "hAlign": "right",
            "vAlign": "bottom"
        }),
    )
    .unwrap();

    exec(
        &mut s,
        "table.columnProperties",
        json!({
            "tableId": tbl_id.0,
            "colIndex": 0,
            "widthVal": 3200,
            "widthUnit": "dxa",
            "hAlign": "center",
            "vAlign": "center"
        }),
    )
    .unwrap();

    exec(
        &mut s,
        "table.cellProperties",
        json!({
            "cellIds": [cell0.0],
            "widthVal": 2500,
            "widthUnit": "pct",
            "margins": { "top": 60, "left": 100 },
            "wrapText": false,
            "hAlign": "both",
            "vAlign": "top"
        }),
    )
    .unwrap();

    exec(
        &mut s,
        "table.cellAlign",
        json!({ "cellIds": [cell0.0], "align": "center", "hAlign": "left" }),
    )
    .unwrap();

    let dist_c = exec(
        &mut s,
        "table.distributeColumns",
        json!({ "tableId": tbl_id.0 }),
    )
    .unwrap();
    assert_eq!(dist_c.data["widthsTwips"].as_array().unwrap().len(), 2);

    let dist_r = exec(
        &mut s,
        "table.distributeRows",
        json!({ "tableId": tbl_id.0 }),
    )
    .unwrap();
    assert_eq!(dist_r.data["rowCount"].as_u64(), Some(2));

    // Reject invalid payloads cleanly.
    assert!(
        exec(
            &mut s,
            "table.cellAlign",
            json!({ "cellIds": [cell0.0], "hAlign": "bad" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "table.columnProperties",
            json!({ "tableId": tbl_id.0, "colIndex": 9 })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "table.advancedProperties",
            json!({ "tableId": tbl_id.0 })
        )
        .is_err()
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

#[test]
fn issue14_barcode_renders_non_empty_pixels_on_blank_and_sandboxed_sessions() {
    use rocx_contracts::PartId;
    use rocx_layout::MediaProbeMap;
    use rocx_paint_ir::{PaintOptions, PredecodedMediaCache, paint_single_page_layout};
    use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    for sandboxed in [false, true] {
        let mut session = blank_session();
        if sandboxed {
            session.install_sandboxed_media_and_fonts(
                Arc::new(PredecodedMediaCache::new()),
                Arc::new(MediaProbeMap::new()),
                &BTreeMap::new(),
            );
        }

        let ins = exec(
            &mut session,
            "insert.barcode",
            json!({
                "symbology": "qrCode",
                "payload": "https://rocx.example/qr",
                "ecLevel": "M",
                "fgHex": "000000",
                "bgHex": "FFFFFF",
                "showHumanText": false,
                "widthEmu": 1_828_800,
                "heightEmu": 1_828_800,
            }),
        )
        .expect("insert qrCode");
        let did = ins.data["drawingId"].as_u64().expect("drawingId");

        let layout = session.ensure_layout().expect("layout").clone();
        let mut opts = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts);
        let list = paint_single_page_layout(&layout, 0, session.package(), session.fonts(), &opts)
            .expect("paint qr page");
        assert!(
            list.commands
                .iter()
                .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
            "expected barcode vector FillPath commands (sandboxed={sandboxed})"
        );
        let page = &layout.pages[0];
        let tile = rasterize_page_tile(
            &list,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: page.width_pt.ceil() as u32,
                height_px: page.height_pt.ceil() as u32,
            },
            &FontRegistryGlyphProvider(session.fonts()),
        )
        .expect("rasterize qr page");
        assert!(
            count_dark_pixels_in_tile(&tile) > 200,
            "QR code must render dark pixels, not an empty image (sandboxed={sandboxed})"
        );

        // Update to Code128 and verify new SVG part is also predecoded and rasterized.
        exec(
            &mut session,
            "barcode.update",
            json!({
                "drawingId": did,
                "symbology": "code128",
                "payload": "ROCX-128",
                "fgHex": "000000",
                "bgHex": "FFFFFF",
                "showHumanText": true,
                "widthEmu": 2_743_200,
                "heightEmu": 914_400,
            }),
        )
        .expect("update code128");
        let layout2 = session.ensure_layout().expect("layout2").clone();
        let mut opts2 = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts2);
        let list2 =
            paint_single_page_layout(&layout2, 0, session.package(), session.fonts(), &opts2)
                .expect("paint code128 page");
        let tile2 = rasterize_page_tile(
            &list2,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: layout2.pages[0].width_pt.ceil() as u32,
                height_px: layout2.pages[0].height_pt.ceil() as u32,
            },
            &FontRegistryGlyphProvider(session.fonts()),
        )
        .expect("rasterize code128 page");
        assert!(
            count_dark_pixels_in_tile(&tile2) > 200,
            "Code128 must render dark pixels (sandboxed={sandboxed})"
        );

        // Undo back to QR code and verify image1.svg still paints cleanly under strict sandbox.
        exec(&mut session, "edit.undo", json!({})).expect("undo update");
        let media1 = PartId::new("word/media/image1.svg").unwrap();
        assert!(session.package().raw_part(&media1).is_some());
        let layout3 = session.ensure_layout().expect("layout3").clone();
        let mut opts3 = PaintOptions::default();
        session.apply_sandbox_media_to_paint_options(&mut opts3);
        let list3 =
            paint_single_page_layout(&layout3, 0, session.package(), session.fonts(), &opts3)
                .expect("paint undo page");
        assert!(
            list3
                .commands
                .iter()
                .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
            "undo should restore predecoded media (sandboxed={sandboxed})"
        );
    }
}

#[test]
fn issue6_sequential_inline_image_inserts_preserve_forward_order() {
    let mut session = blank_session();
    let png1 = make_png_header_bytes(12, 12);
    let png2 = make_png_header_bytes(24, 12);
    let png3 = make_png_header_bytes(36, 12);

    let mut inserted_ids = Vec::new();
    for (name, bytes) in [("img1", png1), ("img2", png2), ("img3", png3)] {
        let out = exec(
                &mut session,
                "image.insert",
                json!({
                    "bytesBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
                    "contentType": "image/png",
                    "name": name,
                }),
            )
            .expect("image.insert");
        inserted_ids.push(rocx_contracts::NodeId(
            out.data["drawingId"].as_u64().expect("drawingId"),
        ));
    }

    let part = session.package().main_part();
    let para_id = session.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(part, para_id).expect("paragraph");
    let mut doc_order = Vec::new();
    fn collect_drawings(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
        if elem.kind == rocx_store::NodeKind::Drawing {
            out.push(elem.id);
            return;
        }
        for child in &elem.children {
            if let OoxmlNode::Element(ce) = child {
                collect_drawings(ce, out);
            }
        }
    }
    collect_drawings(para, &mut doc_order);
    assert_eq!(
        doc_order, inserted_ids,
        "sequential inline image.insert calls must keep forward [img1, img2, img3] order"
    );
}

#[test]
fn insert_shape_supports_arrow_heads_and_expanded_preset_categories() {
    let mut session = blank_session();
    let arrow = exec(
        &mut session,
        "insert.shape",
        json!({
            "preset": "line",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
            "fillHex": null,
            "headEnd": "triangle",
            "tailEnd": "triangle",
        }),
    )
    .expect("insert double arrow line");
    let doc_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize xml"),
    )
    .expect("utf8 xml");
    assert!(arrow.data["drawingId"].is_u64());
    assert!(doc_xml.contains(r#"<a:headEnd type="triangle"/>"#));
    assert!(doc_xml.contains(r#"<a:tailEnd type="triangle"/>"#));

    for prst in ["flowChartDecision", "mathPlus", "actionButtonHome"] {
        let out = exec(&mut session, "insert.shape", json!({ "preset": prst }))
            .expect("insert expanded shape");
        assert_eq!(out.data["preset"], prst);
    }

    assert!(
        exec(
            &mut session,
            "insert.shape",
            json!({ "preset": "line", "headEnd": "invalid" })
        )
        .is_err()
    );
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

#[test]
fn master_doc_expand_unified_layout_toc_find_pdf_edit_and_save_preserves_links() {
    let guard = MasterTestDirGuard::new("expand_save");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter One Alpha", &["First chapter body."]);
    write_headed_chapter_docx(&ch2_path, "Chapter Two Beta", &["Second chapter body."]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Book Preface" }),
    )
    .unwrap();
    exec(&mut session, "insert.toc", json!({ "insertAfter": true })).unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    exec(&mut session, "file.save", json!({})).unwrap();

    let expanded = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert_eq!(expanded.data["expanded"], json!(true));
    assert_eq!(expanded.data["chapterCount"], json!(2));
    assert!(session.is_master_expanded());

    let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed.data["expanded"], json!(true));
    assert_eq!(listed.data["count"], json!(2));
    assert_eq!(listed.data["subDocuments"][0]["locked"], json!(false));
    assert_eq!(listed.data["subDocuments"][0]["dirty"], json!(false));

    // Unified TOC, Find, Layout, and PDF Export.
    exec(&mut session, "fields.updateAll", json!({})).unwrap();
    let find_res = exec(
        &mut session,
        "doc.find",
        json!({ "query": "Chapter Two Beta" }),
    )
    .unwrap();
    assert!(find_res.data["totalMatches"].as_u64().unwrap_or(0) >= 1);
    let layout = session
        .ensure_print_layout_arc()
        .expect("unified print layout");
    assert!(!layout.pages.is_empty());

    let pdf_path = dir.join("book.pdf");
    session
        .export_to_path_with_format(&pdf_path, rocx_io::FormatId::Pdf)
        .expect("export pdf");
    let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    // Edit inside Chapter 1's second block ("First chapter body.").
    let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "EDITED " }),
    )
    .unwrap();

    let listed_dirty = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
    assert_eq!(listed_dirty.data["subDocuments"][0]["dirty"], json!(true));
    assert_eq!(listed_dirty.data["subDocuments"][1]["dirty"], json!(false));

    // Save keeps expanded in-memory view, writes collapsed <w:subDoc> master & updated ch1 on disk.
    exec(&mut session, "file.save", json!({})).unwrap();
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    let disk_master_bytes = std::fs::read(&master_path).unwrap();
    let (disk_master_pkg, _) =
        OoxmlPackage::from_bytes(&disk_master_bytes, &ResourceLimits::default()).unwrap();
    let disk_links = rocx_store::list_master_subdocs(&disk_master_pkg);
    assert_eq!(disk_links.len(), 2);
    assert_eq!(disk_links[0].target_path, "ch1.docx");
    assert_eq!(disk_links[1].target_path, "ch2.docx");

    let ch1_disk_text = read_docx_all_text(&ch1_path);
    assert!(
        ch1_disk_text.contains("EDITED First chapter body."),
        "expected saved ch1 text, got `{ch1_disk_text}`"
    );
}

#[test]
fn master_doc_collapse_save_discard_and_dirty_error() {
    let guard = MasterTestDirGuard::new("collapse_dirty");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Ch1 Title", &["Original body"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();

    let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "DISCARD_ME " }),
    )
    .unwrap();

    let err = exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": false }),
    )
    .expect_err("dirty subdoc without save or discard must fail");
    assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    assert!(session.is_master_expanded());

    let discarded = exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": true }),
    )
    .unwrap();
    assert_eq!(discarded.data["expanded"], json!(false));
    assert_eq!(discarded.data["savedCount"], json!(0));
    assert!(!session.is_master_expanded());
    assert!(!read_docx_all_text(&ch1_path).contains("DISCARD_ME"));

    // Re-expand, edit, and collapse with default saveChanges=true.
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    let ch1_body_id2 = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body_id2, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "PERSIST_ME " }),
    )
    .unwrap();

    let saved = exec(&mut session, "master.collapseSubDocuments", json!({})).unwrap();
    assert_eq!(saved.data["expanded"], json!(false));
    assert_eq!(saved.data["savedCount"], json!(1));
    assert!(read_docx_all_text(&ch1_path).contains("PERSIST_ME Original body"));
}

#[test]
fn master_doc_locks_os_readonly_and_cross_boundary_guards() {
    let guard = MasterTestDirGuard::new("locks_guards");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    write_headed_chapter_docx(&ch1_path, "Ch1", &["Ch1 para 2"]);
    write_headed_chapter_docx(&ch2_path, "Ch2", &["Ch2 para 2"]);

    // Mark ch2.docx OS read-only before expanding.
    let _read_only = ReadOnlyFixture::new(&ch2_path);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    let ins1 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    let ins2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    let r1 = ins1.data["relId"].as_str().unwrap().to_owned();
    let r2 = ins2.data["relId"].as_str().unwrap().to_owned();

    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(!session.subdoc_lock_state(&r1));
    assert!(session.subdoc_lock_state(&r2));
    assert!(session.master_expansion_state().entries[1].os_read_only);
    assert!(
        session
            .print_layout_options()
            .locked_subdoc_rel_ids
            .contains(&r2)
    );
    assert!(
        !session
            .print_layout_options()
            .locked_subdoc_rel_ids
            .contains(&r1)
    );

    // Caret inside locked Ch2 blocks editing, formatting, delete, and check_selection_editable.
    let ch2_p0 = session.master_expansion_state().entries[1].owned_block_ids[0];
    let ch2_p1 = session.master_expansion_state().entries[1].owned_block_ids[1];
    move_caret_to_para(&mut session, ch2_p0, 0);
    assert_eq!(
        crate::commands::check_selection_editable(&session),
        Some("disabledReason.viewing")
    );
    assert_eq!(
        exec(&mut session, "edit.insertText", json!({ "text": "x" }))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        exec(&mut session, "text.bold", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );
    assert_eq!(
        exec(&mut session, "edit.deleteBackward", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Locking Ch1 via master.setSubDocumentLock blocks edits in Ch1 too.
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r1, "locked": true }),
    )
    .unwrap();
    let ch1_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
    let ch1_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_p0, 0);
    assert_eq!(
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "blocked" })
        )
        .unwrap_err()
        .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Unlock Ch1 and Ch2 (with syncFileReadOnly=true).
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r1, "locked": false }),
    )
    .unwrap();
    let unlock2 = exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": r2, "locked": false, "syncFileReadOnly": true }),
    )
    .unwrap();
    assert_eq!(unlock2.data["osReadOnly"], json!(false));
    assert!(
        !std::fs::metadata(&ch2_path)
            .unwrap()
            .permissions()
            .readonly()
    );

    // Cross-boundary selection delete must reject cleanly.
    let part_id = session.package().main_part_id().clone();
    session
        .set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: ch1_p1,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: ch2_p0,
                    utf16_offset: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        exec(&mut session, "edit.deleteBackward", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::Rejected
    );

    // Deleting all blocks of Ch1 or joining across boundary must reject cleanly.
    let del_all_err = session.transact_story(
        StoryScope::Body,
        vec![
            rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p0 },
            rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p1 },
        ],
        rocx_store::TransactionOptions::interactive(),
    );
    assert!(del_all_err.is_err());

    let join_err = session.transact_story(
        StoryScope::Body,
        vec![rocx_store::TreeDocOp::JoinParagraphs {
            first_id: ch1_p1,
            second_id: ch2_p0,
        }],
        rocx_store::TransactionOptions::interactive(),
    );
    assert!(join_err.is_err());

    // Unlocked Ch2 is now editable!
    move_caret_to_para(&mut session, ch2_p1, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Unlocked " }),
    )
    .unwrap();
    assert!(session.master_expansion_state().entries[1].dirty);
}

#[test]
fn master_doc_undo_redo_across_expand_edit_collapse() {
    let guard = MasterTestDirGuard::new("undo_redo");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Undo Chapter", &["Initial line"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    assert!(!session.is_master_expanded());
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(session.is_master_expanded());

    let ch1_body = session.master_expansion_state().entries[0].owned_block_ids[1];
    move_caret_to_para(&mut session, ch1_body, 0);
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Updated " }),
    )
    .unwrap();
    assert!(session.master_expansion_state().entries[0].dirty);

    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": false, "discardChanges": true }),
    )
    .unwrap();
    assert!(!session.is_master_expanded());

    // Undo collapse -> expanded + dirty.
    assert!(session.undo().is_some());
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    // Undo edit -> expanded + clean.
    assert!(session.undo().is_some());
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    // Undo expand -> collapsed + link intact.
    assert!(session.undo().is_some());
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);

    // Redo expand -> edit -> collapse.
    assert!(session.redo().is_some());
    assert!(session.is_master_expanded());
    assert!(!session.master_expansion_state().entries[0].dirty);

    assert!(session.redo().is_some());
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    assert!(session.redo().is_some());
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);
}

#[test]
fn master_doc_create_split_merge_insert_at_selection_and_uri_sandbox_resolution() {
    let guard = MasterTestDirGuard::new("create_split_merge_uri");
    let root_dir = guard.path();
    let book_dir = root_dir.join("book");
    let shared_dir = root_dir.join("shared");
    std::fs::create_dir_all(&book_dir).unwrap();
    std::fs::create_dir_all(&shared_dir).unwrap();

    let outside_dir = temp_master_dir("outside_uri_escape");
    let outside_docx = outside_dir.join("secret.docx");
    write_headed_chapter_docx(&outside_docx, "Secret", &["Outside"]);

    // 1. URI %20, file:///, and ../ inside sandbox read root.
    let ch_space_path = book_dir.join("Chapter One.docx");
    let ch_sibling_path = shared_dir.join("Sibling Ch.docx");
    let ch_file_uri_path = book_dir.join("Uri Chapter.docx");
    write_headed_chapter_docx(&ch_space_path, "Space Chapter", &["Body A", "Body B"]);
    write_headed_chapter_docx(&ch_sibling_path, "Sibling Chapter", &["Sibling body"]);
    write_headed_chapter_docx(&ch_file_uri_path, "URI Chapter", &["URI body"]);

    let mut session = new_confined_master_session(root_dir);
    let master_path = book_dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Insert two paragraphs and test atSelection=true between them.
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Para One" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Para Two" }),
    )
    .unwrap();
    let p0 = session.store().body().index().paragraphs()[0];
    move_caret_to_para(&mut session, p0, 0);

    let ins_at_sel = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "Chapter%20One.docx", "atSelection": true }),
    )
    .unwrap();
    let subdoc_node_id = rocx_contracts::NodeId(ins_at_sel.data["nodeId"].as_u64().unwrap());
    let body_elem = crate::commands::outline::find_body_element(session.package()).unwrap();
    let second_child = body_elem.children[1].as_element().unwrap();
    assert!(
        second_child
            .children
            .iter()
            .any(|c| c.id() == subdoc_node_id),
        "atSelection must insert <w:p><w:subDoc/></w:p> right after p0"
    );

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "../shared/Sibling%20Ch.docx" }),
    )
    .unwrap();
    let file_uri = rocx_store::encode_subdoc_target_uri(&format!(
        "file:///{}",
        ch_file_uri_path.to_string_lossy().replace('\\', "/")
    ));
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": file_uri }),
    )
    .unwrap();

    // Hostile URI / traversal outside sandbox must fail.
    for bad in [
        "../../outside.docx",
        "http://evil.com/ch.docx",
        r"\\server\share\ch.docx",
        "not_docx.txt",
    ] {
        assert!(
            exec(
                &mut session,
                "master.insertSubDocument",
                json!({ "targetPath": bad })
            )
            .is_err(),
            "hostile target `{bad}` must reject"
        );
    }

    // Expand all 3 URI-encoded chapters cleanly.
    let exp = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert_eq!(exp.data["chapterCount"], json!(3));

    // Split first subdocument before its 2nd paragraph ("Body A").
    let first_rel = session.master_expansion_state().entries[0].rel_id.clone();
    let first_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
    let first_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
    assert!(
        exec(
            &mut session,
            "master.splitSubDocument",
            json!({ "relId": first_rel, "splitBeforeNodeId": first_p0 }),
        )
        .is_err(),
        "splitting at first block must fail"
    );
    let split_res = exec(
        &mut session,
        "master.splitSubDocument",
        json!({ "relId": first_rel, "splitBeforeNodeId": first_p1 }),
    )
    .unwrap();
    let split_new_rel = split_res.data["newRelId"].as_str().unwrap().to_owned();
    let split_disk_path =
        std::path::PathBuf::from(split_res.data["resolvedPath"].as_str().unwrap());
    assert!(split_disk_path.exists());
    assert_eq!(session.master_expansion_state().entries.len(), 4);

    // Non-contiguous merge must reject; contiguous merge of first two must succeed.
    let third_rel = session.master_expansion_state().entries[2].rel_id.clone();
    assert!(
        exec(
            &mut session,
            "master.mergeSubDocuments",
            json!({ "relIds": [first_rel.clone(), third_rel] }),
        )
        .is_err()
    );
    let merge_res = exec(
        &mut session,
        "master.mergeSubDocuments",
        json!({ "relIds": [first_rel.clone(), split_new_rel] }),
    )
    .unwrap();
    assert_eq!(merge_res.data["count"], json!(3));
    assert!(
        split_disk_path.exists(),
        "absorbed .docx must remain untouched on disk"
    );
    assert!(read_docx_all_text(&ch_space_path).contains("Body A"));
    assert!(read_docx_all_text(&ch_space_path).contains("Body B"));

    // Collapse and test master.createSubDocument on Heading 1 + body paragraph (non-colliding).
    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": true }),
    )
    .unwrap();

    let p_end = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, p_end, 0);
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Chapter Alpha" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut session, "style.apply", json!({ "styleId": "Normal" })).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Alpha details" }),
    )
    .unwrap();

    let paras_now = session.store().body().index().paragraphs().to_vec();
    let h_alpha = paras_now[paras_now.len() - 2];
    move_caret_to_para(&mut session, h_alpha, 0);
    let created1 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
    assert_eq!(created1.data["targetPath"], json!("Chapter_Alpha.docx"));
    assert!(book_dir.join("Chapter_Alpha.docx").exists());
    assert!(read_docx_all_text(&book_dir.join("Chapter_Alpha.docx")).contains("Alpha details"));

    // Second createSubDocument with same heading produces Chapter_Alpha_2.docx.
    let p_end2 = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, p_end2, 0);
    exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
    exec(
        &mut session,
        "edit.insertText",
        json!({ "text": "Chapter Alpha" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.apply",
        json!({ "styleId": "Heading1" }),
    )
    .unwrap();
    let h_alpha2 = *session.store().body().index().paragraphs().last().unwrap();
    move_caret_to_para(&mut session, h_alpha2, 0);
    let created2 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
    assert_eq!(created2.data["targetPath"], json!("Chapter_Alpha_2.docx"));
    assert!(book_dir.join("Chapter_Alpha_2.docx").exists());

    // Expanded createSubDocument + undo/redo roundtrip.
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    let p0_exp = session.store().body().index().paragraphs()[0];
    move_caret_to_para(&mut session, p0_exp, 0);
    let created_exp = exec(
        &mut session,
        "master.createSubDocument",
        json!({ "startBlockId": p0_exp.0, "endBlockId": p0_exp.0 }),
    )
    .unwrap();
    let exp_count = created_exp.data["count"].as_u64().unwrap();
    assert!(session.undo().is_some());
    assert_eq!(
        session.master_expansion_state().entries.len() as u64,
        exp_count - 1
    );
    assert!(session.redo().is_some());
    assert_eq!(
        session.master_expansion_state().entries.len() as u64,
        exp_count
    );

    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn master_convert_to_master_non_destructive_preserves_review_markup_and_enforces_guards() {
    let guard = MasterTestDirGuard::new("convert_to_master");
    let dir = guard.path();
    let out_dir = dir.join("converted");
    let outside_dir = dir.join("outside_escape");
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let source_path = dir.join("source_book.docx");
    let body_xml = r#"
            <w:p><w:r><w:t>Preamble Title</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
            <w:p>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:t>Reviewed text </w:t></w:r>
                <w:ins w:id="2" w:author="Reviewer" w:date="2026-01-01T00:00:00Z"><w:r><w:t>inserted</w:t></w:r></w:ins>
                <w:commentRangeEnd w:id="1"/>
                <w:r><w:commentReference w:id="1"/></w:r>
            </w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
            <w:p><w:r><w:t>Second chapter content</w:t></w:r></w:p>
        "#;
    let comments_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="1" w:author="Reviewer" w:date="2026-01-01T00:00:00Z" w:initials="R"><w:p><w:r><w:t>Check wording</w:t></w:r></w:p></w:comment></w:comments>"#;
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{}"/></Types>"#,
        rocx_store::CONTENT_TYPE_COMMENTS
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="comments.xml"/></Relationships>"#,
        rocx_store::REL_TYPE_COMMENTS
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let source_bytes = rocx_store::write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ])
    .unwrap();
    std::fs::write(&source_path, &source_bytes).unwrap();

    let sandbox = crate::sandbox::PathSandbox::confined(
        vec![dir.to_path_buf()],
        vec![dir.to_path_buf(), out_dir.clone()],
    );
    let cfg = SessionConfig {
        sandbox,
        ..SessionConfig::default()
    };
    let (source_pkg, _) =
        OoxmlPackage::from_bytes(&source_bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session =
        EditorSession::from_package(source_pkg, Some(source_path.clone()), cfg).unwrap();
    // Verify conversion works even in read-only viewing mode AND with trackRevisions active.
    session.set_viewing_mode(true);
    assert!(session.can_execute(&cmd("master.convertToMaster")).enabled);

    let rev_before = session.snapshot().revision;
    let outcome = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "prefix": "part_",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": true,
        }),
    )
    .unwrap();

    assert!(!outcome.changed);
    assert_eq!(session.snapshot().revision, rev_before);
    assert!(!rocx_store::package_has_subdocs(session.package()));
    assert_eq!(std::fs::read(&source_path).unwrap(), source_bytes);
    assert_eq!(outcome.data["subdocCount"], json!(2));
    assert_eq!(outcome.data["preambleBlocks"], json!(1));

    let master_out = out_dir.join("BookMaster.docx");
    let sub1_out = out_dir.join("chapters").join("part_01_Chapter_One.docx");
    let sub2_out = out_dir.join("chapters").join("part_02_Chapter_Two.docx");
    assert!(master_out.exists());
    assert!(sub1_out.exists());
    assert!(sub2_out.exists());

    let (master_pkg, _) = OoxmlPackage::from_bytes(
        &std::fs::read(&master_out).unwrap(),
        &ResourceLimits::DEFAULT,
    )
    .unwrap();
    rocx_store::validate_package_invariants(&master_pkg).unwrap();
    let links = rocx_store::list_master_subdocs(&master_pkg);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].target_path, "chapters/part_01_Chapter_One.docx");
    assert_eq!(links[1].target_path, "chapters/part_02_Chapter_Two.docx");

    let sub1_bytes = std::fs::read(&sub1_out).unwrap();
    let (sub1_pkg, _) = OoxmlPackage::from_bytes(&sub1_bytes, &ResourceLimits::DEFAULT).unwrap();
    rocx_store::validate_package_invariants(&sub1_pkg).unwrap();
    let sub1_doc_xml = rocx_store::serialize_ooxml_element(&sub1_pkg.main_part().root)
        .expect("serialize sub1 document");
    let sub1_text = read_docx_all_text(&sub1_out);
    assert!(sub1_text.contains("Chapter One"));
    assert!(sub1_text.contains("Reviewed text"));
    assert!(
        sub1_pkg
            .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
            .is_some(),
        "subdocument 1 must preserve word/comments.xml"
    );
    assert!(
        sub1_doc_xml.contains("<w:ins"),
        "subdocument 1 must preserve tracked insertion"
    );

    // Overwrite protection rejects re-running without overwriteExisting: true
    let collide_err = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "prefix": "part_",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": true,
        }),
    )
    .expect_err("must reject existing output without overwriteExisting");
    assert_eq!(collide_err.control_error_code(), ControlErrorCode::Rejected);

    // Explicit overwriteExisting: true + keepPreambleInMaster: false + subdocFilenames works
    let overwrite_ok = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": out_dir.to_string_lossy(),
            "folderLayout": "subdocsInSubfolder",
            "subfolderName": "chapters",
            "masterFilename": "BookMaster.docx",
            "splitStartBlocks": [1, 3],
            "keepPreambleInMaster": false,
            "overwriteExisting": true,
            "subdocFilenames": ["Custom_One.docx", "Custom_Two.docx"],
        }),
    )
    .unwrap();
    assert_eq!(overwrite_ok.data["preambleBlocks"], json!(0));
    assert!(out_dir.join("chapters").join("Custom_One.docx").exists());

    // Source collision rejected even with overwriteExisting: true
    let src_collide = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": dir.to_string_lossy(),
            "masterFilename": "source_book.docx",
            "splitStartBlocks": [1, 3],
            "overwriteExisting": true,
        }),
    )
    .expect_err("must never overwrite active source document");
    assert_eq!(src_collide.control_error_code(), ControlErrorCode::Rejected);

    // Sandbox escape outside write_roots rejected
    let escape_dir = guard
        .path()
        .parent()
        .unwrap()
        .join("outside_sandbox_target");
    let sandbox_err = exec(
        &mut session,
        "master.convertToMaster",
        json!({
            "targetDir": escape_dir.to_string_lossy(),
            "masterFilename": "Master.docx",
            "splitStartBlocks": [1, 3],
        }),
    )
    .expect_err("must reject targetDir outside sandbox");
    assert_eq!(sandbox_err.control_error_code(), ControlErrorCode::Rejected);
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

#[test]
fn master_apply_template_to_all_dotx_updates_master_and_unlocked_skips_locked_and_readonly() {
    let guard = MasterTestDirGuard::new("apply_tpl_dotx");
    let dir = guard.path();

    let tpl_path = dir.join("Corporate.dotx");
    let dotx_bytes = build_custom_dotx_bytes("Facet", "224466", "BrandAccent", 11906, 16838);
    std::fs::write(&tpl_path, &dotx_bytes).unwrap();

    let ch1_path = dir.join("ch1_unlocked.docx");
    let ch2_path = dir.join("ch2_locked.docx");
    let ch3_path = dir.join("ch3_readonly.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Unlocked body."]);
    write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Locked body."]);
    write_headed_chapter_docx(&ch3_path, "Chapter 3", &["Readonly body."]);

    let ch2_orig_bytes = std::fs::read(&ch2_path).unwrap();
    let ch3_orig_bytes = std::fs::read(&ch3_path).unwrap();
    let _read_only = ReadOnlyFixture::new(&ch3_path);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    assert!(
        !session
            .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
            .enabled,
        "command must be disabled before inserting subdocuments"
    );

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1_unlocked.docx" }),
    )
    .unwrap();
    let ins2 = exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2_locked.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch3_readonly.docx" }),
    )
    .unwrap();
    let ch2_rel = ins2.data["relId"].as_str().unwrap().to_owned();
    exec(
        &mut session,
        "master.setSubDocumentLock",
        json!({ "relId": ch2_rel, "locked": true }),
    )
    .unwrap();

    assert!(
        session
            .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
            .enabled
    );

    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({
            "templatePath": tpl_path.to_string_lossy(),
            "overwriteExistingStyles": true,
            "copyTheme": true,
            "applyPageSetup": true,
            "attachTemplate": true,
            "updateStylesOnOpen": true,
            "applyToMaster": true,
        }),
    )
    .expect("applyTemplateToAll should succeed");

    assert_eq!(res.data["masterUpdated"], json!(true));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1_unlocked.docx"]));
    assert_eq!(
        res.data["skippedLocked"],
        json!(["ch2_locked.docx", "ch3_readonly.docx"])
    );
    assert_eq!(res.data["failedSubdocs"], json!([]));
    assert!(res.data["stylesImported"].as_u64().unwrap_or(0) >= 1);
    assert!(res.data["stylesUpdated"].as_u64().unwrap_or(0) >= 1);

    // Master updated in session & <w:subDoc> links preserved.
    assert_eq!(
        style_color_val(session.package(), "Heading1").as_deref(),
        Some("224466")
    );
    assert!(rocx_store::get_style(session.package(), "BrandAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(session.package()).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert_eq!(
        package_pg_sz(session.package()),
        Some(("11906".to_owned(), "16838".to_owned()))
    );
    assert!(package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));
    assert!(package_settings_has_child(
        session.package(),
        "updateStylesOnOpen"
    ));
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 3);

    // Unlocked ch1 on disk updated with styles, theme, pgSz, attachedTemplate, updateStylesOnOpen.
    let ch1_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_pkg, _) = OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_pkg, "Heading1").as_deref(),
        Some("224466")
    );
    assert!(rocx_store::get_style(&ch1_pkg, "BrandAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert_eq!(
        package_pg_sz(&ch1_pkg),
        Some(("11906".to_owned(), "16838".to_owned()))
    );
    assert!(package_settings_has_child(&ch1_pkg, "attachedTemplate"));
    assert!(package_settings_has_child(&ch1_pkg, "updateStylesOnOpen"));

    // Locked and OS read-only subdocs remain byte-for-byte untouched on disk.
    assert_eq!(std::fs::read(&ch2_path).unwrap(), ch2_orig_bytes);
    assert_eq!(std::fs::read(&ch3_path).unwrap(), ch3_orig_bytes);
}

#[test]
fn master_apply_template_to_all_sync_from_master_does_not_modify_master_or_attach_template() {
    let guard = MasterTestDirGuard::new("sync_from_master");
    let dir = guard.path();
    let ch1_path = dir.join("ch1.docx");
    write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Chapter body."]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    exec(
        &mut session,
        "design.applyTheme",
        json!({ "theme": "Integral" }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.modify",
        json!({
            "styleId": "Heading1",
            "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "style.create",
        json!({
            "styleId": "MasterSyncStyle",
            "name": "MasterSyncStyle",
            "kind": "paragraph",
            "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
        }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();

    let rev_before = session.snapshot().revision;
    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({ "attachTemplate": true }),
    )
    .expect("sync from master should succeed");

    assert_eq!(res.data["masterUpdated"], json!(false));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1.docx"]));
    assert_eq!(session.snapshot().revision, rev_before);
    assert!(!package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));

    let ch1_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_pkg, _) = OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_pkg, "Heading1").as_deref(),
        Some("AA1122")
    );
    assert!(rocx_store::get_style(&ch1_pkg, "MasterSyncStyle").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("1CADE4")
    );
    assert!(!package_settings_has_child(&ch1_pkg, "attachedTemplate"));
}

#[test]
fn master_apply_template_to_all_expanded_preserves_subdocs_comments_and_tracked_changes() {
    let guard = MasterTestDirGuard::new("apply_tpl_expanded");
    let dir = guard.path();

    let tpl_path = dir.join("CorpExpanded.dotx");
    let dotx_bytes = build_custom_dotx_bytes("Facet", "336699", "ExpandedAccent", 11906, 16838);
    std::fs::write(&tpl_path, &dotx_bytes).unwrap();

    // Build ch1 with a comment and a tracked insertion (<w:ins>), with track_revisions disabled
    // afterwards so the package remains writable by master commands.
    let ch1_path = dir.join("ch1.docx");
    let ch2_path = dir.join("ch2.docx");
    {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut s =
            EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(
            &mut s,
            "edit.insertText",
            json!({ "text": "Tracked base text" }),
        )
        .unwrap();
        let p_id = super::super::outline::find_body_element(s.package())
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .unwrap()
            .id;
        move_caret_to_para(&mut s, p_id, 0);
        exec(&mut s, "comment.create", json!({ "text": "Review note" })).unwrap();
        exec(
            &mut s,
            "review.toggleTrackChanges",
            json!({ "enabled": true }),
        )
        .unwrap();
        move_caret_to_para(&mut s, p_id, 7);
        exec(&mut s, "edit.insertText", json!({ "text": "INSERTED " })).unwrap();
        exec(
            &mut s,
            "review.toggleTrackChanges",
            json!({ "enabled": false }),
        )
        .unwrap();
        std::fs::write(&ch1_path, s.package().to_bytes().unwrap()).unwrap();
    }
    write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Second chapter"]);

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch1.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "ch2.docx" }),
    )
    .unwrap();
    exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
    assert!(session.is_master_expanded());

    // Make ch1 dirty in expanded view before applying the template.
    let ch1_para_id = session.master_expansion_state().entries[0].owned_block_ids[0];
    move_caret_to_para(&mut session, ch1_para_id, 0);
    exec(&mut session, "edit.insertText", json!({ "text": "DIRTY " })).unwrap();
    assert!(session.master_expansion_state().entries[0].dirty);

    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({
            "templatePath": tpl_path.to_string_lossy(),
            "updateStylesOnOpen": true,
        }),
    )
    .expect("applyTemplateToAll in expanded mode should succeed");
    assert_eq!(res.data["masterUpdated"], json!(true));
    assert_eq!(res.data["updatedSubdocs"], json!(["ch1.docx", "ch2.docx"]));
    assert!(session.is_master_expanded());
    assert!(session.master_expansion_state().entries[0].dirty);

    // Collapse with saveChanges: true and verify updated template survived in both Master and dirty ch1!
    exec(
        &mut session,
        "master.collapseSubDocuments",
        json!({ "saveChanges": true }),
    )
    .unwrap();
    assert!(!session.is_master_expanded());
    assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 2);
    assert_eq!(
        style_color_val(session.package(), "Heading1").as_deref(),
        Some("336699")
    );
    assert!(package_settings_has_child(
        session.package(),
        "attachedTemplate"
    ));

    let ch1_disk_bytes = std::fs::read(&ch1_path).unwrap();
    let (ch1_disk_pkg, _) =
        OoxmlPackage::from_bytes(&ch1_disk_bytes, &ResourceLimits::default()).unwrap();
    assert_eq!(
        style_color_val(&ch1_disk_pkg, "Heading1").as_deref(),
        Some("336699")
    );
    assert!(rocx_store::get_style(&ch1_disk_pkg, "ExpandedAccent").is_some());
    assert_eq!(
        rocx_layout::ThemeCatalog::from_package(&ch1_disk_pkg).resolve_color("accent1"),
        rocx_layout::RgbColor::from_hex("90C226")
    );
    assert!(package_settings_has_child(
        &ch1_disk_pkg,
        "attachedTemplate"
    ));
    assert!(package_settings_has_child(
        &ch1_disk_pkg,
        "updateStylesOnOpen"
    ));
    let ch1_main_xml =
        String::from_utf8(rocx_store::serialize_ooxml_part(ch1_disk_pkg.main_part()).unwrap())
            .unwrap();
    assert!(ch1_main_xml.contains("DIRTY "));
    assert!(ch1_main_xml.contains("<w:ins"));
    assert!(
        ch1_disk_pkg
            .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
            .is_some()
    );
}

#[test]
fn master_apply_template_to_all_rejects_sandbox_escapes_bad_params_and_protected_subdocs() {
    let guard = MasterTestDirGuard::new("apply_tpl_errors");
    let dir = guard.path();
    let outside_dir = temp_master_dir("apply_tpl_outside");
    let outside_tpl = outside_dir.join("Outside.dotx");
    let outside_sub = outside_dir.join("outside_sub.docx");
    std::fs::write(
        &outside_tpl,
        build_custom_dotx_bytes("Facet", "224466", "OutsideStyle", 11906, 16838),
    )
    .unwrap();
    write_headed_chapter_docx(&outside_sub, "Outside", &["Untouched"]);
    let outside_sub_orig = std::fs::read(&outside_sub).unwrap();

    let txt_path = dir.join("not_a_template.txt");
    std::fs::write(&txt_path, b"plain text").unwrap();

    let protected_sub = dir.join("protected.docx");
    {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut s =
            EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(
            &mut s,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforcement": true }),
        )
        .unwrap();
        std::fs::write(&protected_sub, s.package().to_bytes().unwrap()).unwrap();
    }
    let protected_orig = std::fs::read(&protected_sub).unwrap();

    let tpl_path = dir.join("Valid.dotx");
    std::fs::write(
        &tpl_path,
        build_custom_dotx_bytes("Facet", "224466", "ValidAccent", 11906, 16838),
    )
    .unwrap();

    let mut session = new_confined_master_session(dir);
    let master_path = dir.join("master.docx");
    exec(
        &mut session,
        "file.saveAs",
        json!({ "path": master_path.to_string_lossy() }),
    )
    .unwrap();

    // Reject when no subdocuments exist.
    assert!(exec(&mut session, "master.applyTemplateToAll", json!({})).is_err());

    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": outside_sub.to_string_lossy() }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "missing.docx" }),
    )
    .unwrap();
    exec(
        &mut session,
        "master.insertSubDocument",
        json!({ "targetPath": "protected.docx" }),
    )
    .unwrap();

    // Reject unknown key and empty templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "bogusKey": true })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": "   " })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));

    // Reject out-of-sandbox templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": outside_tpl.to_string_lossy() })
        )
        .unwrap_err(),
        CommandError::SandboxViolation(_)
    ));

    // Reject non-OOXML templatePath.
    assert!(matches!(
        exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": txt_path.to_string_lossy() })
        )
        .unwrap_err(),
        CommandError::BadRequest(_)
    ));

    // Valid templatePath reports out-of-sandbox & missing subdocs in failedSubdocs,
    // protected subdoc in skippedLocked, and leaves outside & protected files untouched.
    let res = exec(
        &mut session,
        "master.applyTemplateToAll",
        json!({ "templatePath": tpl_path.to_string_lossy() }),
    )
    .unwrap();
    assert_eq!(res.data["updatedSubdocs"], json!([]));
    assert_eq!(res.data["skippedLocked"], json!(["protected.docx"]));
    let failed = res.data["failedSubdocs"].as_array().unwrap();
    assert_eq!(failed.len(), 2);
    assert_eq!(std::fs::read(&outside_sub).unwrap(), outside_sub_orig);
    assert_eq!(std::fs::read(&protected_sub).unwrap(), protected_orig);

    let _ = std::fs::remove_dir_all(&outside_dir);
}

#[test]
fn chart_commands_mutate_re_evaluate_layout_and_roundtrip_undo_redo() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CHART, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_PACKAGE, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><wp:docPr id="1" name="Chart 1"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let chart_xml = format!(
        r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Old</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>S1</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
  <c:externalData r:id="rIdXlsx"/>
</c:chartSpace>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#
    );
    let chart_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdXlsx" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/data1.xlsx"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        (
            "word/charts/_rels/chart1.xml.rels".into(),
            chart_rels.as_bytes(),
        ),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
        ("word/embeddings/data1.xlsx".into(), b"PK\x03\x04stub"),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let drawing_id = *session
        .store()
        .open_story(&rocx_store::StoryScope::Body)
        .expect("body story")
        .index()
        .drawings()
        .first()
        .expect("drawing");
    let did = drawing_id.0;
    let layout_before = session.ensure_layout_arc().expect("initial layout cache");

    exec(
        &mut session,
        "chart.setTitle",
        json!({ "drawingId": did, "title": "Forecast" }),
    )
    .expect("chart.setTitle");
    exec(
        &mut session,
        "chart.setLegend",
        json!({ "drawingId": did, "visible": true, "pos": "t" }),
    )
    .expect("chart.setLegend");
    exec(
            &mut session,
            "chart.setAxisBounds",
            json!({ "drawingId": did, "target": "primaryValue", "min": 0, "max": 100, "reversed": true, "title": "USD" }),
        )
        .expect("chart.setAxisBounds");
    exec(
            &mut session,
            "chart.updateSeries",
            json!({ "drawingId": did, "seriesIndex": 0, "name": "Actual", "categories": ["X", "Y", "Z"], "values": [15, 45, 90] }),
        )
        .expect("chart.updateSeries");
    exec(
        &mut session,
        "chart.setType",
        json!({ "drawingId": did, "type": "doughnut" }),
    )
    .expect("chart.setType");

    let inspected =
        exec(&mut session, "chart.inspect", json!({ "drawingId": did })).expect("chart.inspect");
    assert_eq!(inspected.data["title"].as_str(), Some("Forecast"));
    assert_eq!(inspected.data["plotKind"].as_str(), Some("doughnut"));
    assert_eq!(inspected.data["hasExternalData"].as_bool(), Some(false));
    assert_eq!(
        inspected.data["series"][0]["values"],
        json!([15.0, 45.0, 90.0])
    );

    // Live EditorSession layout cache is invalidated and re-evaluates cleanly.
    let layout_after = session.ensure_layout_arc().expect("invalidated layout");
    assert!(!std::sync::Arc::ptr_eq(&layout_before, &layout_after));
    let has_shape_title = |doc: &rocx_layout::DocumentLayout, expected: &str| {
        let rocx_layout::BlockBox::Paragraph(p) = &doc.pages[0].columns[0].blocks[0] else {
            return false;
        };
        p.lines[0].spacers.iter().any(|sp| match &sp.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) => db
                .diagram_shapes
                .iter()
                .any(|s| s.runs.iter().any(|r| r.synthetic_text() == Some(expected))),
            _ => false,
        })
    };
    assert!(has_shape_title(&layout_after, "Forecast"));

    // Undo restores externalData, original type, and live session cache.
    for _ in 0..5 {
        exec(&mut session, "edit.undo", json!({})).expect("undo");
    }
    let restored = exec(&mut session, "chart.inspect", json!({ "drawingId": did }))
        .expect("chart.inspect restored");
    assert_eq!(restored.data["title"].as_str(), Some("Old"));
    assert_eq!(restored.data["plotKind"].as_str(), Some("col"));
    assert_eq!(restored.data["hasExternalData"].as_bool(), Some(true));
    let layout_restored = session.ensure_layout_arc().expect("restored layout");
    assert!(!std::sync::Arc::ptr_eq(&layout_after, &layout_restored));
    assert!(has_shape_title(&layout_restored, "Old"));
}

#[test]
fn chart_commands_resolve_header_story_chart_from_body_selection() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CHART, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}"><w:p><w:r><w:drawing><wp:inline><wp:extent cx="3000000" cy="1800000"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdHdrChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:hdr>"#
    );
    let chart_xml = format!(
        r#"<c:chartSpace xmlns:c="{C_NS}"><c:chart><c:title><c:tx><c:v>HeaderTitle</c:v></c:tx></c:title><c:plotArea><c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>4</c:v></c:pt><c:pt idx="1"><c:v>9</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let hdr_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHdrChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/_rels/header1.xml.rels".into(), hdr_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        ("word/header1.xml".into(), hdr_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    assert_eq!(*session.selection().story(), StoryScope::Body);
    let hdr_did = *session
        .store_mut()
        .story_store(StoryScope::HeaderFooter {
            rel_id: "rIdHdr".to_owned(),
        })
        .expect("header story")
        .index()
        .drawings()
        .first()
        .expect("header drawing");
    let did = hdr_did.0;
    let insp =
        exec(&mut session, "chart.inspect", json!({ "drawingId": did })).expect("inspect hdr");
    assert_eq!(insp.data["title"].as_str(), Some("HeaderTitle"));
    exec(
        &mut session,
        "chart.setTitle",
        json!({ "drawingId": did, "title": "UpdatedHdr" }),
    )
    .expect("setTitle hdr");
    let insp2 =
        exec(&mut session, "chart.inspect", json!({ "drawingId": did })).expect("inspect hdr 2");
    assert_eq!(insp2.data["title"].as_str(), Some("UpdatedHdr"));
}

#[test]
fn insert_legacy_form_field_and_repeating_section_commands_dispatch_and_undo() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, W15_NS, WML_NS, serialize_ooxml_part, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:p><w:r><w:t>Lead</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w15:repeatingSection><w15:sectionTitle w15:val="Row"/></w15:repeatingSection></w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent><w:p><w:r><w:t>First</w:t></w:r></w:p></w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

    exec(
        &mut s,
        "insert.legacyFormField",
        json!({ "kind": "text", "name": "F1", "defaultText": "Val" }),
    )
    .expect("insert legacy text");
    exec(
        &mut s,
        "insert.legacyFormField",
        json!({ "kind": "checkbox", "checked": true }),
    )
    .expect("insert legacy checkbox");
    exec(
        &mut s,
        "insert.legacyFormField",
        json!({ "kind": "dropdown", "entries": ["A", "B"], "selectedIndex": 1 }),
    )
    .expect("insert legacy dropdown");
    assert!(matches!(
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "unknown" })
        ),
        Err(CommandError::BadRequest(_))
    ));
    assert!(matches!(
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "text", "maxLength": -5 })
        ),
        Err(CommandError::BadRequest(_))
    ));
    assert!(matches!(
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "checkbox", "sizeHalfPt": 99999 })
        ),
        Err(CommandError::BadRequest(_))
    ));
    assert!(matches!(
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "dropdown", "entries": ["A"], "selectedIndex": -1 })
        ),
        Err(CommandError::BadRequest(_))
    ));

    let xml = String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
    assert!(xml.contains("FORMTEXT"));
    assert!(xml.contains("FORMCHECKBOX"));
    assert!(xml.contains("FORMDROPDOWN"));

    exec(&mut s, "insert.contentControl", json!({ "kind": "group" })).expect("insert group SDT");
    exec(
        &mut s,
        "insert.contentControl",
        json!({ "kind": "docPartObj", "gallery": "Headers", "unique": true }),
    )
    .expect("insert docPartObj SDT");

    let listed = exec(&mut s, "form.listControls", json!({})).expect("list controls");
    let arr = listed.data["controls"].as_array().unwrap();
    let dp_obj = arr.iter().find(|c| c["kind"] == "docPartObj").unwrap();
    assert_eq!(dp_obj["gallery"].as_str(), Some("Headers"));
    assert_eq!(dp_obj["unique"].as_bool(), Some(true));
    let rep_sec = arr
        .iter()
        .find(|c| c["kind"] == "repeatingSection")
        .unwrap();
    assert_eq!(rep_sec["sectionTitle"].as_str(), Some("Row"));
    assert_eq!(rep_sec["allowInsertDelete"].as_bool(), Some(true));
    let section_id = rep_sec["sdtId"].as_u64().unwrap();
    exec(
        &mut s,
        "form.insertRepeatingSectionItem",
        json!({ "sdtId": section_id }),
    )
    .expect("insert repeating section item");

    let listed2 = exec(&mut s, "form.listControls", json!({})).unwrap();
    let item_ids: Vec<u64> = listed2.data["controls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "repeatingSectionItem")
        .filter_map(|c| c["sdtId"].as_u64())
        .collect();
    assert_eq!(item_ids.len(), 2);

    exec(
        &mut s,
        "form.duplicateRepeatingSectionItem",
        json!({ "sdtId": item_ids[0], "insertAfter": true }),
    )
    .expect("duplicate repeating item");
    exec(
        &mut s,
        "form.reorderRepeatingSectionItem",
        json!({ "sdtId": item_ids[0], "targetIndex": 2 }),
    )
    .expect("reorder repeating item");
    exec(
        &mut s,
        "form.removeRepeatingSectionItem",
        json!({ "sdtId": item_ids[1] }),
    )
    .expect("remove repeating item");
}
