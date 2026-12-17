use super::*;

#[test]
fn resolves_locat_cscat_when_lotype_cstype_unrecognized_and_scans_all_cats() {
    let cat_layout = r#"<dgm:layoutDef xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" uniqueId="urn:vendor:custom99"><dgm:title val="Custom Visual"/><dgm:catLst><dgm:cat type="vendorGroup" pri="1000"/><dgm:cat type="pyramid" pri="2000"/></dgm:catLst></dgm:layoutDef>"#;
    let cat_colors = r#"<dgm:colorsDef xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" uniqueId="urn:vendor:pal99"><dgm:title val="Neutral Set"/><dgm:catLst><dgm:cat type="vendorSet" pri="1000"/><dgm:cat type="monochrome" pri="2000"/></dgm:catLst></dgm:colorsDef>"#;
    let cat_data = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:ptLst><dgm:pt modelId="{0}" type="doc"><dgm:prSet loTypeId="urn:vendor:custom99" csTypeId="urn:vendor:pal99"/></dgm:pt></dgm:ptLst><dgm:cxnLst/></dgm:dataModel>"#;

    let mut warnings = WarningCollector::new(8);
    let dp = build_ooxml_part(
        PartId::new("word/diagrams/data1.xml").unwrap(),
        CONTENT_TYPE_DIAGRAM_DATA,
        &read_xml_bounded(cat_data.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
        &mut warnings,
    )
    .unwrap();
    let lp = build_ooxml_part(
        PartId::new("word/diagrams/layout1.xml").unwrap(),
        CONTENT_TYPE_DIAGRAM_LAYOUT,
        &read_xml_bounded(cat_layout.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
        &mut warnings,
    )
    .unwrap();
    let cp = build_ooxml_part(
        PartId::new("word/diagrams/colors1.xml").unwrap(),
        CONTENT_TYPE_DIAGRAM_COLORS,
        &read_xml_bounded(cat_colors.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
        &mut warnings,
    )
    .unwrap();

    assert_eq!(
        resolve_layout_from_parts(&dp, Some(&lp)),
        SmartArtLayoutKind::BasicPyramid
    );
    assert_eq!(
        resolve_palette_from_parts(&dp, Some(&cp)),
        SmartArtColorPalette::Monochrome
    );

    let cat_only_data = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:ptLst><dgm:pt modelId="{0}" type="doc"><dgm:prSet loTypeId="urn:microsoft.com/office/officeart/2005/8/layout/radial2" loCatId="cycle" csTypeId="urn:microsoft.com/office/officeart/2005/8/colors/accent4_1" csCatId="colorful"/></dgm:pt></dgm:ptLst><dgm:cxnLst/></dgm:dataModel>"#;
    let dp2 = build_ooxml_part(
        PartId::new("word/diagrams/data2.xml").unwrap(),
        CONTENT_TYPE_DIAGRAM_DATA,
        &read_xml_bounded(cat_only_data.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
        &mut warnings,
    )
    .unwrap();
    assert_eq!(
        resolve_layout_from_parts(&dp2, None),
        SmartArtLayoutKind::BasicCycle
    );
    assert_eq!(
        resolve_palette_from_parts(&dp2, None),
        SmartArtColorPalette::Colorful
    );
}

#[test]
fn all_eleven_layouts_build_valid_drawing_xml_and_preserve_assistant_roles() {
    let all_layouts = [
        SmartArtLayoutKind::BasicBlockList,
        SmartArtLayoutKind::BasicProcess,
        SmartArtLayoutKind::BasicCycle,
        SmartArtLayoutKind::Hierarchy,
        SmartArtLayoutKind::BasicMatrix,
        SmartArtLayoutKind::BasicPyramid,
        SmartArtLayoutKind::RadialVenn,
        SmartArtLayoutKind::OrgChart,
        SmartArtLayoutKind::ChevronProcess,
        SmartArtLayoutKind::PictureAccentList,
        SmartArtLayoutKind::VerticalTimeline,
    ];
    let nodes = vec![
        SmartArtNode {
            id: "boss".to_owned(),
            label: "Director".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: vec![
                SmartArtNode {
                    id: "ea".to_owned(),
                    label: "Executive Asst".to_owned(),
                    role: SmartArtNodeRole::Assistant,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "lead".to_owned(),
                    label: "Lead Engineer".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        },
        SmartArtNode {
            id: "ops".to_owned(),
            label: "Operations".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        },
        SmartArtNode {
            id: "qa".to_owned(),
            label: "Quality".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        },
    ];

    let data_id = PartId::new("word/diagrams/data1.xml").unwrap();
    let draw_id = PartId::new("word/diagrams/drawing1.xml").unwrap();
    for layout in all_layouts {
        let spec = SmartArtSpec {
            layout,
            palette: SmartArtColorPalette::Colorful,
            width_emu: DEFAULT_SMARTART_WIDTH_EMU,
            height_emu: DEFAULT_SMARTART_HEIGHT_EMU,
            nodes: nodes.clone(),
        };
        let data_part = build_diagram_data_part_with_drawing(data_id.clone(), &spec, Some("rId1"));
        assert!(!is_diagram_drawing_invalidated(&data_part));
        let parsed_nodes = parse_diagram_data_part(&data_part);
        assert_eq!(parsed_nodes, nodes);
        assert_eq!(
            parsed_nodes[0].children[0].role,
            SmartArtNodeRole::Assistant
        );

        let layout_part =
            build_diagram_layout_part(PartId::new("word/diagrams/layout1.xml").unwrap(), layout);
        assert_eq!(
            resolve_layout_from_parts(&data_part, Some(&layout_part)),
            layout
        );

        let drawing_part = build_diagram_drawing_part(draw_id.clone(), &spec);
        assert_eq!(drawing_part.content_type, CONTENT_TYPE_DIAGRAM_DRAWING);
        let bytes = crate::serialize_ooxml_part(&drawing_part).expect("serialize dsp:drawing");
        let xml = String::from_utf8(bytes).expect("utf8");
        assert!(xml.contains("<dsp:drawing"));
        assert!(xml.contains("<dsp:spTree>"));
        assert!(xml.contains("Director"));
        assert!(xml.contains("Operations"));
    }

    let inv_xml = format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:dsp="{DSP_NS}"><dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId=""/></dgm:ext></dgm:extLst></dgm:dataModel>"#
    );
    let mut warnings = WarningCollector::new(8);
    let inv_part = build_ooxml_part(
        data_id,
        CONTENT_TYPE_DIAGRAM_DATA,
        &read_xml_bounded(inv_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap(),
        &mut warnings,
    )
    .unwrap();
    assert!(is_diagram_drawing_invalidated(&inv_part));
}
