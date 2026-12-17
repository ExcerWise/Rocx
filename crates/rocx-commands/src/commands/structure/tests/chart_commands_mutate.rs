use super::*;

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
