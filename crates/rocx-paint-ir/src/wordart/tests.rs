use super::*;
use crate::DisplayCommand;
use crate::painter::PaintOptions;
use kurbo::Shape as _;
use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, W14_NS, WML_NS, WPS_NS, write_zip_deterministic,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn all_presets() -> [TextWarpPreset; 37] {
    [
        TextWarpPreset::NoShape,
        TextWarpPreset::Plain,
        TextWarpPreset::ArchUp,
        TextWarpPreset::ArchDown,
        TextWarpPreset::ArchUpPour,
        TextWarpPreset::ArchDownPour,
        TextWarpPreset::Circle,
        TextWarpPreset::CirclePour,
        TextWarpPreset::Button,
        TextWarpPreset::ButtonPour,
        TextWarpPreset::CurveUp,
        TextWarpPreset::CurveDown,
        TextWarpPreset::CanUp,
        TextWarpPreset::CanDown,
        TextWarpPreset::Wave1,
        TextWarpPreset::Wave2,
        TextWarpPreset::Wave4,
        TextWarpPreset::DoubleWave1,
        TextWarpPreset::Inflate,
        TextWarpPreset::Deflate,
        TextWarpPreset::InflateBottom,
        TextWarpPreset::DeflateBottom,
        TextWarpPreset::InflateTop,
        TextWarpPreset::DeflateTop,
        TextWarpPreset::Chevron,
        TextWarpPreset::ChevronInverted,
        TextWarpPreset::Triangle,
        TextWarpPreset::TriangleInverted,
        TextWarpPreset::SlantUp,
        TextWarpPreset::SlantDown,
        TextWarpPreset::CascadeUp,
        TextWarpPreset::CascadeDown,
        TextWarpPreset::FadeRight,
        TextWarpPreset::FadeLeft,
        TextWarpPreset::FadeUp,
        TextWarpPreset::FadeDown,
        TextWarpPreset::Stop,
    ]
}

#[test]
fn all_37_wordart_presets_produce_finite_non_degenerate_warps() {
    let rect = Rect::new(40.0, 60.0, 440.0, 180.0);
    let y_bounds = (70.0, 170.0);
    let samples = [
        Point::new(60.0, 80.0),
        Point::new(240.0, 120.0),
        Point::new(420.0, 160.0),
    ];
    let mut signatures = BTreeSet::new();
    for preset in all_presets() {
        let warp = TextWarpSpec {
            preset,
            adj1: None,
            adj2: None,
        };
        let mut sig = Vec::new();
        for &pt in &samples {
            let out = warp_point(&warp, rect, y_bounds, pt);
            assert!(out.x.is_finite() && out.y.is_finite(), "{preset:?}");
            assert!(
                out.x.abs() <= MAX_WARP_COORD_PT && out.y.abs() <= MAX_WARP_COORD_PT,
                "{preset:?} out of bounds: {out:?}"
            );
            sig.push((out.x * 100.0).round() as i64);
            sig.push((out.y * 100.0).round() as i64);
        }
        if !preset.is_identity() {
            assert!(
                signatures.insert(sig),
                "duplicate warp signature for {preset:?}"
            );
        }
    }
    assert_eq!(signatures.len(), 35);
}

#[test]
fn flatten_and_subdivide_enforces_vertex_budget_and_handles_degenerate_rects() {
    let mut rect_path = BezPath::new();
    rect_path.move_to((0.0, 0.0));
    rect_path.line_to((200.0, 0.0));
    rect_path.curve_to((220.0, 40.0), (220.0, 80.0), (200.0, 120.0));
    rect_path.line_to((0.0, 120.0));
    rect_path.close_path();

    let sub = flatten_and_subdivide(&rect_path, 4.0, MAX_WARP_VERTICES_PER_GLYPH);
    let vert_count = sub
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_) | PathEl::LineTo(_)))
        .count();
    assert!(
        vert_count > 10,
        "long straight edges and curves should subdivide"
    );
    assert!(vert_count <= MAX_WARP_VERTICES_PER_GLYPH);

    // Tight hostile cap strictly enforces limit.
    let capped = flatten_and_subdivide(&rect_path, 0.5, 16);
    let capped_verts = capped
        .elements()
        .iter()
        .filter(|e| matches!(e, PathEl::MoveTo(_) | PathEl::LineTo(_)))
        .count();
    assert!(capped_verts <= 16);

    // Zero-size / NaN box bounds and NaN points are safe no-ops.
    let warp = TextWarpSpec {
        preset: TextWarpPreset::ArchUp,
        adj1: None,
        adj2: None,
    };
    assert!(WordArtWarpContext::from_runs(&warp, Rect::ZERO, &[]).is_none());
    assert!(
        WordArtWarpContext::from_runs(&warp, Rect::new(0.0, 0.0, f64::NAN, 100.0), &[]).is_none()
    );
    let pt = warp_point(&warp, Rect::ZERO, (0.0, 10.0), Point::new(f64::NAN, 5.0));
    assert_eq!(pt, Point::ZERO);
}

#[test]
fn wordart_drawing_box_emits_warped_commands_and_actual_text_metadata() {
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="3657600" cy="1097280"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr>
                                        <w:sz w:val="48"/>
                                        <w14:glow w14:rad="50800"><w14:srgbClr w14:val="FFD700"/></w14:glow>
                                        <w14:textOutline w14:w="12700"><w14:solidFill><w14:srgbClr w14:val="002266"/></w14:solidFill></w14:textOutline>
                                        <w14:textFill><w14:gradFill>
                                            <w14:gsLst>
                                                <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF4400"/></w14:gs>
                                                <w14:gs w14:pos="100000"><w14:srgbClr w14:val="FFCC00"/></w14:gs>
                                            </w14:gsLst>
                                            <w14:lin w14:ang="5400000"/>
                                        </w14:gradFill></w14:textFill>
                                    </w:rPr>
                                    <w:t>WarpArt</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr>
                                    <a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let (pages, semantics) = crate::paint_document_layout_with_semantics(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions::default(),
    )
    .expect("paint");
    let cmds = &pages[0].commands;
    assert!(
            cmds.iter().any(|c| matches!(c, DisplayCommand::PushLayer { blur_radius_pt, .. } if *blur_radius_pt > 0.0)),
            "expected w14:glow blurred layer around warped path"
        );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::FillPathBrush(_))),
        "expected linear gradient FillPathBrush for warped WordArt text"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::StrokePathBrush(_))),
        "expected StrokePathBrush for warped WordArt w14:textOutline"
    );
    assert!(
        semantics[0]
            .run_texts
            .values()
            .any(|s| s.text.contains("WarpArt")),
        "expected PDF ActualText semantic metadata recorded on warped WordArt command"
    );
}

#[test]
fn vertical_wordart_textbox_warps_in_page_space_and_gates_decorations() {
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="2743200"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr>
                                        <w:sz w:val="36"/>
                                        <w:u w:val="single"/>
                                        <w:strike/>
                                        <w:em w:val="dot"/>
                                        <w14:textFill><w14:solidFill><w14:srgbClr w14:val="2266CC"/></w14:solidFill></w14:textFill>
                                    </w:rPr>
                                    <w:t>VertArt</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="vert270">
                                    <a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="2743200"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="36"/><w:u w:val="single"/><w:em w:val="dot"/></w:rPr>
                                    <w:t>漢字Ab</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="eaVert">
                                    <a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp>
                                </wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let (pages, semantics) = crate::paint_document_layout_with_semantics(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions::default(),
    )
    .expect("paint");

    // Verify compute_runs_y_bounds expands across the full vertical column for vert270.
    let vertical_drawings: Vec<_> = layout.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.lines.iter().flat_map(|l| l.spacers.iter())),
            _ => None,
        })
        .flatten()
        .filter_map(|sp| match &sp.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .collect();
    assert_eq!(vertical_drawings.len(), 2);
    let y_bounds_0 =
        compute_blocks_y_bounds(&vertical_drawings[0].textbox_blocks).expect("vert270 y bounds");
    assert!(
        y_bounds_0.1 - y_bounds_0.0 > 30.0,
        "vert270 column y_bounds must cover glyph span: {y_bounds_0:?}"
    );

    let cmds = &pages[0].commands;
    let warped_fills: Vec<kurbo::Rect> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::FillPath { path, .. } => Some(path.bounding_box()),
            _ => None,
        })
        .collect();
    assert!(
        warped_fills.len() >= 2,
        "expected warped FillPath commands for vertical textboxes"
    );
    for bb in &warped_fills {
        assert!(
            bb.width() > 2.0
                && bb.height() > 2.0
                && bb.x0 >= 40.0
                && bb.y0 >= 40.0
                && bb.x1 <= 560.0
                && bb.y1 <= 400.0,
            "warped vertical glyph path must live directly in page textbox bounds, got {bb:?}"
        );
    }
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushTransform(_))),
        "vertical/rotated WordArt must warp directly in page space without enclosing PushTransform"
    );
    assert!(
        !cmds.iter().skip(1).any(|c| matches!(
            c,
            DisplayCommand::FillRect { .. }
                | DisplayCommand::StrokePath { .. }
                | DisplayCommand::DrawGlyphRun { .. }
        )),
        "unwarped underlines, strikes, and emphasis marks must be suppressed on vertical WordArt: {cmds:#?}"
    );
    assert!(
        semantics[0]
            .run_texts
            .values()
            .any(|s| s.text.contains("VertArt")),
        "expected PDF ActualText for vert270 WordArt"
    );
}
