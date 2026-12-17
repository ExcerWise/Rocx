use super::*;
use crate::painter::{PaintOptions, paint_document_layout};
use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, W14_NS, WML_NS, WPS_NS, write_zip_deterministic,
};
use std::collections::BTreeMap;
use std::sync::Arc;

fn build_minimal_docx(doc_xml: &str) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                    <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="32"/></w:rPr>
                </w:style>
            </w:styles>"#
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
    parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0
}

fn paint_doc(doc_xml: &str) -> Vec<PageDisplayList> {
    let pkg = build_minimal_docx(doc_xml);
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint")
}

#[test]
fn legacy_outline_suppresses_body_fill_unless_w14_text_fill_present() {
    let hollow = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:outline/></w:rPr><w:t>Hollow</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    let cmds_hollow = &hollow[0].commands;
    assert!(
        cmds_hollow
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeGlyphRun(_))),
        "expected StrokeGlyphRun for w:outline"
    );
    assert!(
        !cmds_hollow
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. })),
        "hollow w:outline without w14:textFill must suppress glyph fill"
    );

    let filled_outline = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body>
                <w:p><w:r><w:rPr>
                    <w:outline/>
                    <w14:textFill><w14:solidFill><w14:srgbClr w14:val="CC2200"/></w14:solidFill></w14:textFill>
                </w:rPr><w:t>Filled</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    let cmds_filled = &filled_outline[0].commands;
    assert!(
        cmds_filled
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
    );
    assert!(
        cmds_filled
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeGlyphRun(_)))
    );

    let relief = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:rPr><w:shadow/></w:rPr><w:t>Sh</w:t></w:r>
                    <w:r><w:rPr><w:emboss/></w:rPr><w:t>Em</w:t></w:r>
                    <w:r><w:rPr><w:imprint/></w:rPr><w:t>Im</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    let glyph_runs = relief[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
        .count();
    // Shadow adds +1, emboss adds +2, imprint adds +2, plus 3 foreground runs = 8 runs.
    assert_eq!(
        glyph_runs, 8,
        "expected shadow/emboss/imprint offset runs + foreground runs"
    );
}

#[test]
fn all_seven_w14_effects_render_deterministically_for_horizontal_and_vertical_runs() {
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let effects_xml = r#"
            <w14:glow w14:rad="76200"><w14:srgbClr w14:val="00AAFF"><w14:alpha w14:val="75000"/></w14:srgbClr></w14:glow>
            <w14:shadow w14:blurRad="38100" w14:dist="25400" w14:dir="2700000" w14:sx="100000" w14:sy="100000">
                <w14:srgbClr w14:val="000000"><w14:alpha w14:val="50000"/></w14:srgbClr>
            </w14:shadow>
            <w14:reflection w14:stA="60000" w14:endA="0" w14:dist="12700"/>
            <w14:textOutline w14:w="19050" w14:cap="rnd" w14:cmpd="sng">
                <w14:solidFill><w14:srgbClr w14:val="112233"/></w14:solidFill>
                <w14:prstDash w14:val="dash"/>
            </w14:textOutline>
            <w14:textFill><w14:gradFill>
                <w14:gsLst>
                    <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF2200"/></w14:gs>
                    <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0044FF"/></w14:gs>
                </w14:gsLst>
                <w14:lin w14:ang="0"/>
            </w14:gradFill></w14:textFill>
            <w14:scene3d><w14:camera w14:prst="isometricTopUp"/></w14:scene3d>
            <w14:props3d w14:extrusionH="76200" w14:contourW="12700">
                <w14:bevelT w14:w="25400" w14:h="25400" w14:prst="circle"/>
            </w14:props3d>
        "#;
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p><w:r><w:rPr>{effects_xml}</w:rPr><w:t>Horiz</w:t></w:r></w:p>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="914400" cy="1828800"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r><w:rPr>{effects_xml}</w:rPr><w:t>Vert</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="vert270"/>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let p1 = paint_doc(&doc_xml);
    let p2 = paint_doc(&doc_xml);
    assert_eq!(p1[0].content_hash(), p2[0].content_hash());

    let cmds = &p1[0].commands;
    let blurred_layers = cmds
            .iter()
            .filter(|c| matches!(c, DisplayCommand::PushLayer { blur_radius_pt, .. } if *blur_radius_pt > 0.0))
            .count();
    assert!(
        blurred_layers >= 4,
        "expected glow+shadow layers on horizontal and vertical runs"
    );
    let grad_fills = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillPathBrush(_)))
        .count();
    assert!(
        grad_fills >= 4,
        "expected gradient fills and reflections on both runs"
    );
    let stroked_runs = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokeGlyphRun(_)))
        .count();
    assert!(
        stroked_runs >= 4,
        "expected outline + contour strokes on both runs"
    );
}

#[test]
fn glow_blur_bleed_affects_adjacent_tile_content_hash() {
    let plain = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Bleed</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    let glowed = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body>
                <w:p><w:r><w:rPr>
                    <w14:glow w14:rad="381000"><w14:srgbClr w14:val="FF8800"><w14:alpha w14:val="90000"/></w14:srgbClr></w14:glow>
                </w:rPr><w:t>Bleed</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    // Tile positioned slightly left/above glyph ink inside the ~15pt glow bleed margin.
    let near_bleed_tile = Rect::new(46.0, 56.0, 68.0, 76.0);
    assert_ne!(
        plain[0].tile_content_hash(near_bleed_tile),
        glowed[0].tile_content_hash(near_bleed_tile),
        "tile within blur bleed radius must invalidate tile_content_hash"
    );
}

#[test]
fn reflection_tints_from_w14_text_fill_before_base_color() {
    let reflected = paint_doc(&format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}"><w:body>
                <w:p><w:r><w:rPr>
                    <w14:textFill><w14:solidFill><w14:srgbClr w14:val="22AA44"/></w14:solidFill></w14:textFill>
                    <w14:reflection w14:stA="70000" w14:endA="0" w14:dist="12700"/>
                </w:rPr><w:t>Tint</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    ));
    let refl_cmd = reflected[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::FillPathBrush(b) => Some(&b.brush),
            _ => None,
        })
        .expect("reflection FillPathBrush");
    match refl_cmd {
        PaintBrush::LinearGradient { stops, .. } => {
            assert_eq!(stops[0].color.r, 0x22);
            assert_eq!(stops[0].color.g, 0xAA);
            assert_eq!(stops[0].color.b, 0x44);
        }
        other => panic!("expected linear gradient reflection brush, got {other:?}"),
    }
}
