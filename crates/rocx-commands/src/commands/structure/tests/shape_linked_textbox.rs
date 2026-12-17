use super::*;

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

    let para_el = super::super::find_element_in_part(
        session.package().main_part(),
        super::super::NodeId(para_eq_id),
    )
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
