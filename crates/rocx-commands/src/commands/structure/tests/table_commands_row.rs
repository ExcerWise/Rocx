use super::*;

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
    let first_p = super::super::first_paragraph_inside(tbl_elem).unwrap();
    super::super::collect_table_cell_ids(tbl_elem, &mut tc_ids);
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
    super::super::collect_table_cell_ids(tbl_elem_now, &mut live_tcs);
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
    let live_p = super::super::first_paragraph_inside(tbl_elem_after).unwrap();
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
    let notes_part = super::super::story_part(s.package(), &notes_scope).expect("footnotes part");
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
fn image_transform_history_group_coalesces_undo() {
    let mut s = blank_session();
    let ins = exec(
        &mut s,
        "image.insert",
        json!({
            "bytesBase64": TINY_PNG_B64,
            "contentType": "image/png",
            "widthEmu": 914_400,
            "heightEmu": 914_400,
        }),
    )
    .unwrap();
    let did = ins.data["drawingId"].as_u64().unwrap();

    exec(
        &mut s,
        "image.transform",
        json!({ "drawingId": did, "rotation60k": 900_000, "historyGroup": 42 }),
    )
    .unwrap();
    exec(
        &mut s,
        "image.transform",
        json!({ "drawingId": did, "rotation60k": 2_250_000, "historyGroup": 42 }),
    )
    .unwrap();
    assert!(drawing_part_xml(&s).contains(r#"rot="2250000""#));

    exec(&mut s, "edit.undo", json!({})).unwrap();
    assert!(!drawing_part_xml(&s).contains(r#"rot="2250000""#));
    assert!(!drawing_part_xml(&s).contains(r#"rot="900000""#));
}
