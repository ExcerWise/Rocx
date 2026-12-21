use super::*;

#[test]
fn paragraph_tabs_replaces_and_validates_tab_stops() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(slot_state(&session, "format.tabs").enabled);

    let out = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 1440, "alignment": "center", "leader": "dot" }],
                "inForcePositionsTwips": [720]
            }),
        ))
        .unwrap();
    assert!(out.changed);

    let xml =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
            xml.contains(
                r#"<w:tabs><w:tab w:val="clear" w:pos="720"/><w:tab w:val="center" w:leader="dot" w:pos="1440"/></w:tabs>"#
            ),
            "unexpected tabs xml: {xml}"
        );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undone =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(!xml_undone.contains("<w:tabs"));

    // Supports `num` alignment + `middleDot` leader via format.tabs slot as well.
    execute_slot(
        &mut session,
        "format.tabs",
        Some(json!({
            "stops": [{ "positionTwips": 2160, "alignment": "num", "leader": "middleDot" }]
        })),
    )
    .unwrap();
    let xml_num =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_num.contains(r#"<w:tab w:val="num" w:leader="middleDot" w:pos="2160"/>"#));

    // Out-of-range twips trigger CommandError::Rejected.
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [{ "positionTwips": 40_000, "alignment": "left" }]
            }),
        ))
        .expect_err("out-of-range twips must reject");
    assert!(matches!(err, CommandError::Rejected(_)), "got {err:?}");

    let err_clear = session
        .execute_command(CommandRequest::new(
            CommandId::new("paragraph.tabs").unwrap(),
            json!({
                "stops": [],
                "inForcePositionsTwips": [-40_000]
            }),
        ))
        .expect_err("out-of-range inForcePositionsTwips must reject");
    assert!(
        matches!(err_clear, CommandError::Rejected(_)),
        "got {err_clear:?}"
    );
}

#[test]
fn extended_character_and_pagination_commands_roundtrip_and_undo() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello" }),
        ))
        .unwrap();
    let part_id = session.package().main_part_id().clone();
    let para_id = super::super::collect_story_paragraphs(session.package().main_part())[0];
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: 5,
                },
            )
            .unwrap(),
        )
        .unwrap();

    verify_extended_char_commands(&mut session);
    verify_pagination_roundtrip_and_undo(&mut session);
    verify_collapsed_pending_extended_props(&mut session, para_id);
    rocx_store::validate_package_invariants(session.package()).expect("valid docx invariants");
}

#[test]
fn extended_character_and_pagination_track_changes_roundtrip() {
    let mut tracked_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    tracked_session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tracked" }),
        ))
        .unwrap();
    let t_part_id = tracked_session.package().main_part_id().clone();
    let t_para_id =
        super::super::collect_story_paragraphs(tracked_session.package().main_part())[0];
    tracked_session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: t_part_id.clone(),
                    paragraph_id: t_para_id,
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: t_part_id,
                    paragraph_id: t_para_id,
                    utf16_offset: 7,
                },
            )
            .unwrap(),
        )
        .unwrap();
    tracked_session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .unwrap();
    for (cmd, params) in [
        ("text.caps", json!({ "value": true })),
        ("text.doubleStrike", json!({ "value": true })),
        ("text.letterSpacing", json!({ "pt": 1.5 })),
        ("text.position", json!({ "pt": 2.5 })),
        (
            "paragraph.pagination",
            json!({ "keepNext": true, "widowControl": false }),
        ),
    ] {
        tracked_session
            .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
            .unwrap();
    }
    assert!(
        tracked_session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active
    );
    assert!(
        tracked_session
            .can_execute(&CommandId::new("text.doubleStrike").unwrap())
            .active
    );
    let tracked_xml =
        String::from_utf8(serialize_ooxml_part(tracked_session.package().main_part()).unwrap())
            .unwrap();
    assert!(tracked_xml.contains("<w:rPrChange"));
    assert!(tracked_xml.contains("<w:pPrChange"));
    rocx_store::validate_package_invariants(tracked_session.package())
        .expect("tracked docx invariants");
}

#[test]
fn extended_character_caps_mutual_exclusivity_under_style_inheritance() {
    let styles = r#"
            <w:style w:type="paragraph" w:styleId="SmallCapsStyle">
                <w:name w:val="SmallCapsStyle"/>
                <w:rPr><w:smallCaps/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="CapsStyle">
                <w:name w:val="CapsStyle"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
    let body = r#"
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>Both</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="SmallCapsStyle"/></w:pPr><w:r><w:rPr><w:smallCaps w:val="0"/></w:rPr><w:t>Suppressed</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps/></w:rPr><w:t>SymBoth</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="CapsStyle"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>SymSuppressed</w:t></w:r></w:p>
        "#;
    let mut session = session_with_style_and_body(styles, body);
    let part_id = session.package().main_part_id().clone();
    let paras = super::super::collect_story_paragraphs(session.package().main_part());

    // Case 1 & 2: Style sets smallCaps; run has direct <w:smallCaps/> or <w:smallCaps w:val="0"/>.
    for (idx, len) in [(0usize, 4u32), (1usize, 10u32)] {
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: len,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.caps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "para {idx}: caps should be active"
        );
        assert!(
            !session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active,
            "para {idx}: smallCaps must be suppressed despite style inheritance"
        );
    }

    // Case 3 & 4 (symmetric): Style sets caps; run has direct <w:caps/> or <w:caps w:val="0"/>.
    for (idx, len) in [(2usize, 7u32), (3usize, 13u32)] {
        session
            .set_selection(
                crate::selection::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[idx],
                        utf16_offset: len,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.smallCaps").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();
        assert!(
            session
                .can_execute(&CommandId::new("text.smallCaps").unwrap())
                .active,
            "para {idx}: smallCaps should be active"
        );
        assert!(
            !session
                .can_execute(&CommandId::new("text.caps").unwrap())
                .active,
            "para {idx}: caps must be suppressed despite style inheritance"
        );
    }
}

#[test]
fn style_inherited_run_toggles_preserve_suppression_and_avoid_spurious_zero() {
    let styles = r#"
            <w:style w:type="paragraph" w:styleId="CapsPara">
                <w:name w:val="CapsPara"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
            <w:style w:type="character" w:styleId="CharCaps">
                <w:name w:val="CharCaps"/>
                <w:rPr><w:caps/></w:rPr>
            </w:style>
        "#;
    let body = r#"
            <w:p><w:pPr><w:pStyle w:val="CapsPara"/></w:pPr><w:r><w:rPr><w:caps w:val="0"/></w:rPr><w:t>ParaSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:rStyle w:val="CharCaps"/><w:caps w:val="0"/></w:rPr><w:t>CharSuppressed</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallA</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:smallCaps/></w:rPr><w:t>DirectSmallB</w:t></w:r></w:p>
            <w:p><w:r><w:t>Plain</w:t></w:r></w:p>
        "#;
    let mut session = session_with_style_and_body(styles, body);
    let part_id = session.package().main_part_id().clone();
    let paras = super::super::collect_story_paragraphs(session.package().main_part());

    // (a1) Paragraph style sets <w:caps/>, run has <w:caps w:val="0"/> -> text.caps { value: false } preserves caps = false.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 14,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "para 0: caps must stay false after confirming false"
    );

    // (a2) Character style <w:rStyle w:val="CharCaps"/> sets <w:caps/>, run has <w:caps w:val="0"/>.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 14,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "para 1 ranged: caps must stay false under rStyle"
    );

    // Collapsed caret on the <w:rStyle w:val="CharCaps"/> run with <w:caps w:val="0"/>:
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: paras[1],
                utf16_offset: 2,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({ "value": false }),
        ))
        .unwrap();
    let pending = session
        .pending_run_props()
        .expect("collapsed caret sets pending_run_props");
    assert!(
        pending
            .iter()
            .any(|p| p.local_name == "caps"
                && p.attributes.get("val").map(String::as_str) == Some("0")),
        "collapsed caret under rStyle must preserve <w:caps w:val=\"0\"/>, got {pending:?}"
    );

    // (b) Direct-only <w:smallCaps/> without style:
    // Toggling text.caps removes <w:smallCaps/> cleanly without emitting <w:smallCaps w:val="0"/>.
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[2],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[2],
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({}),
        ))
        .unwrap();
    let para2_el =
        super::super::find_element_in_part(session.package().main_part(), paras[2]).unwrap();
    let para2_xml = format!("{para2_el:?}");
    assert!(
        !para2_xml.contains("smallCaps"),
        "direct smallCaps must be removed cleanly without w:val=\"0\": {para2_xml}"
    );

    // Toggling text.smallCaps off on direct-only <w:smallCaps/> removes it without emitting w:val="0".
    session
        .set_selection(
            crate::selection::DocumentSelection::new(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[3],
                    utf16_offset: 0,
                },
                rocx_layout::CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: paras[3],
                    utf16_offset: 12,
                },
            )
            .unwrap(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.smallCaps").unwrap(),
            json!({}),
        ))
        .unwrap();
    let para3_el =
        super::super::find_element_in_part(session.package().main_part(), paras[3]).unwrap();
    let para3_xml = format!("{para3_el:?}");
    assert!(
        !para3_xml.contains("smallCaps"),
        "toggling off direct smallCaps must remove it cleanly without w:val=\"0\": {para3_xml}"
    );

    // (c) prop_bool_active treats "off" as false, and collapsed caret after style.apply sees CharCaps.
    assert!(!super::super::prop_bool_active(
        &[rocx_store::OoxmlProperty::val("caps", "off")],
        "caps"
    ));
    session
        .set_selection(crate::selection::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: paras[4],
                utf16_offset: 2,
            },
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("style.apply").unwrap(),
            json!({ "styleId": "CharCaps" }),
        ))
        .unwrap();
    assert!(
        session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "collapsed caret after style.apply(CharCaps) must report caps active"
    );
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.caps").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert!(
        !session
            .can_execute(&CommandId::new("text.caps").unwrap())
            .active,
        "toggling text.caps after style.apply(CharCaps) must turn caps off"
    );
}

#[test]
fn section_page_setup_extended_handles_simultaneous_gutter_and_margin_swaps_and_columns() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // Start with wide gutter (7200) and normal 1in (1440) margins on 12240pt-wide Letter.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({ "gutterTwips": 7200 }),
        ))
        .unwrap();

    // Simultaneous gutter decrease (7200 -> 0) + margin widen (1440 -> 5000 each) + columns + mirrorMargins.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "pageWidthTwips": 12240,
                "pageHeightTwips": 15840,
                "orientation": "portrait",
                "marginTopTwips": 1080,
                "marginRightTwips": 5000,
                "marginBottomTwips": 1080,
                "marginLeftTwips": 5000,
                "gutterTwips": 0,
                "rtlGutter": true,
                "mirrorMargins": true,
                "verticalAlign": "center",
                "columns": {
                    "count": 2,
                    "spaceTwips": 360,
                    "equalWidth": true,
                    "separator": true
                }
            }),
        ))
        .expect("gutter decrease + margin widen must succeed atomically");

    let xml_a =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_a.contains(r#"w:left="5000""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:right="5000""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:gutter="0""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:num="2""#), "{xml_a}");
    assert!(xml_a.contains(r#"w:sep="1""#), "{xml_a}");

    // Simultaneous gutter increase (0 -> 7200) + margin narrow (5000 -> 1440 each).
    session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "marginLeftTwips": 1440,
                "marginRightTwips": 1440,
                "gutterTwips": 7200,
                "mirrorMargins": false,
            }),
        ))
        .expect("gutter increase + margin narrow must succeed atomically");

    let xml_b =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_b.contains(r#"w:left="1440""#), "{xml_b}");
    assert!(xml_b.contains(r#"w:right="1440""#), "{xml_b}");
    assert!(xml_b.contains(r#"w:gutter="7200""#), "{xml_b}");

    // Single undo restores the 5000/5000/0 state + mirrorMargins=true in one step.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.undo").unwrap(),
            json!({}),
        ))
        .unwrap();
    let xml_undo =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(xml_undo.contains(r#"w:left="5000""#), "{xml_undo}");
    assert!(xml_undo.contains(r#"w:gutter="0""#), "{xml_undo}");

    // Invalid simultaneous margins + gutter >= page width must fail cleanly without mutating state.
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("section.pageSetupExtended").unwrap(),
            json!({
                "marginLeftTwips": 6000,
                "marginRightTwips": 6000,
                "gutterTwips": 1000,
                "mirrorMargins": false,
            }),
        ))
        .expect_err("oversized margins + gutter must fail");
    assert!(matches!(err, CommandError::Rejected(_)));
    let xml_after_err =
        String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap()).unwrap();
    assert!(
        xml_after_err.contains(r#"w:left="5000""#),
        "{xml_after_err}"
    );
    assert!(xml_after_err.contains(r#"w:gutter="0""#), "{xml_after_err}");
}

#[test]
fn font_advanced_typography_commands_roundtrip() {
    use rocx_contracts::{
        FontVariationCoord, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    };
    use rocx_fonts::FontCapabilities;
    use rocx_store::{
        OoxmlNode, ops::find_element_in_part, read_rpr_opentype, read_rpr_variations,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Typography" }),
        ))
        .expect("insert text");
    let pid = session.store().body().index().paragraphs()[0];
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 0, "focusOffset": 10 }),
        ))
        .expect("select text");

    // 1) font.capabilities inspects bundled Carlito.
    let cap_out = session
        .execute_command(CommandRequest::new(
            CommandId::new("font.capabilities").unwrap(),
            json!({ "family": "Carlito" }),
        ))
        .expect("font.capabilities succeeds");
    let caps: FontCapabilities =
        serde_json::from_value(cap_out.data).expect("deserialize FontCapabilities");
    assert_eq!(caps.family, "Carlito");
    assert!(caps.open_type_features.iter().any(|f| &f.tag == b"liga"));

    // 2) text.openType sets w14 features, charScalePct, and kerningMinPt.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({
                "ligatures": "standardContextual",
                "numForm": "oldStyle",
                "numSpacing": "tabular",
                "contextualAlternates": true,
                "stylisticSets": ["ss01", "ss04"],
                "charScalePct": 120,
                "kerningMinPt": 10.5
            }),
        ))
        .expect("text.openType succeeds");

    // 3) text.fontVariations sets axes and rejects invalid tags/counts.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({
                "axes": [
                    { "tag": "wght", "value": 650.0 },
                    { "tag": "wdth", "value": 95.0 }
                ]
            }),
        ))
        .expect("text.fontVariations succeeds");

    let para = find_element_in_part(session.package().main_part(), pid).unwrap();
    let rpr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    let ot = read_rpr_opentype(rpr);
    assert_eq!(ot.ligatures, Some(OpenTypeLigatures::StandardContextual));
    assert_eq!(ot.num_form, OpenTypeNumForm::OldStyle);
    assert_eq!(ot.num_spacing, OpenTypeNumSpacing::Tabular);
    assert_eq!(ot.contextual_alternates, Some(true));
    assert_eq!(ot.stylistic_sets, (1 << 0) | (1 << 3));
    assert_eq!(
        read_rpr_variations(rpr),
        vec![
            FontVariationCoord::new(*b"wght", 650.0).unwrap(),
            FontVariationCoord::new(*b"wdth", 95.0).unwrap(),
        ]
    );

    // Invalid inputs rejected cleanly.
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "charScalePct": 700 }),
            ))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [{ "tag": "bad", "value": 400.0 }] }),
            ))
            .is_err()
    );

    // Empty axes clears variable font coordinates.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [] }),
        ))
        .expect("clear axes");
    let para_cleared = find_element_in_part(session.package().main_part(), pid).unwrap();
    let rpr_cleared = para_cleared
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert!(read_rpr_variations(rpr_cleared).is_empty());

    // Collapsed caret queues pending OpenType & variable axes onto subsequently typed text.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.setSelection").unwrap(),
            json!({ "nodeId": pid.0, "anchorOffset": 10, "focusOffset": 10 }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.openType").unwrap(),
            json!({ "ligatures": "historical", "charScalePct": 110 }),
        ))
        .expect("collapsed openType");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("text.fontVariations").unwrap(),
            json!({ "axes": [{ "tag": "wght", "value": 550.0 }] }),
        ))
        .expect("collapsed variations");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Tail" }),
        ))
        .expect("insert text with pending typography");
    let para_tail = find_element_in_part(session.package().main_part(), pid).unwrap();
    let last_rpr = para_tail
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("r"))
        .unwrap()
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .unwrap();
    assert_eq!(
        read_rpr_opentype(last_rpr).ligatures,
        Some(OpenTypeLigatures::Historical)
    );
    assert_eq!(
        read_rpr_variations(last_rpr),
        vec![FontVariationCoord::new(*b"wght", 550.0).unwrap()]
    );

    // Tracked Changes blocks text.openType and text.fontVariations cleanly.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").unwrap(),
            json!({ "enabled": true }),
        ))
        .expect("enable track changes");
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.openType").unwrap(),
                json!({ "ligatures": "none" }),
            ))
            .is_err()
    );
    assert!(
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.fontVariations").unwrap(),
                json!({ "axes": [] }),
            ))
            .is_err()
    );
}
