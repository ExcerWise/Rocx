#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, RgbColor, layout_document_full};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, PaintBrush, Rgba8};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const V_NS: &str = "urn:schemas-microsoft-com:vml";

fn pattern_gif_bytes() -> Vec<u8> {
    let mut img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
    for i in 0..8 {
        img.put_pixel(i, 0, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(0, i, image::Rgba([0, 0, 0, 255]));
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Gif)
        .expect("encode pattern gif");
    out
}

fn solid_png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

fn build_pkg(doc_xml: &str, media_name: &str, media_bytes: Vec<u8>) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let settings_xml =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:displayBackgroundShape/></w:settings>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="gif" ContentType="image/gif"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdMedia" Type="{REL_TYPE_IMAGE}" Target="media/{media_name}"/></Relationships>"#
    );
    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(format!("word/media/{media_name}"), media_bytes);

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

#[test]
fn vml_pattern_page_background_paints_recolored_tile_image() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="{V_NS}" xmlns:r="{R_NS}">
            <w:background w:color="C0C0C0">
                <v:background id="_x0000_s1025" fillcolor="silver">
                    <v:fill r:id="rIdMedia" color2="yellow" type="pattern"/>
                </v:background>
            </w:background>
            <w:body>
                <w:p/>
                <w:sectPr><w:pgSz w:w="8392" w:h="5954" w:orient="landscape"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, "pattern.gif", pattern_gif_bytes());
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.page_background.is_some());

    let painted =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let img_cmd = painted[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::FillPathBrush(cmd) => match &cmd.brush {
                PaintBrush::Pattern { image, .. } => Some(image),
                _ => None,
            },
            _ => None,
        })
        .expect("pattern background must emit FillPathBrush(Pattern)");

    let has_silver = img_cmd
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] == 0xC0 && px[1] == 0xC0 && px[2] == 0xC0);
    let has_yellow = img_cmd
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] == 0xFF && px[1] == 0xFF && px[2] == 0x00);
    assert!(
        has_silver,
        "expected silver foreground pixels from fillcolor"
    );
    assert!(has_yellow, "expected yellow background pixels from color2");
}

#[test]
fn shape_gradient_pattern_and_striped_shd_emit_native_brush_fills() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:shd w:val="horzStripe" w:color="FF0000" w:fill="0000FF"/></w:pPr>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="914400"/>
                                <wp:docPr id="1" name="GradBox"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>
                                                <a:gradFill>
                                                    <a:gsLst>
                                                        <a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs>
                                                        <a:gs pos="100000"><a:srgbClr val="00FF00"/></a:gs>
                                                    </a:gsLst>
                                                    <a:lin ang="0"/>
                                                </a:gradFill>
                                            </wps:spPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, "dot.png", solid_png_bytes(4, 4, [0, 0, 255, 255]));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let has_pattern = painted[0].commands.iter().any(|c| {
        matches!(
            c,
            DisplayCommand::FillPathBrush(cmd) if matches!(cmd.brush, PaintBrush::Pattern { .. })
        )
    });
    let has_linear = painted[0].commands.iter().any(|c| {
        matches!(
            c,
            DisplayCommand::FillPathBrush(cmd) if matches!(cmd.brush, PaintBrush::LinearGradient { .. })
        )
    });
    assert!(
        has_pattern && has_linear,
        "expected FillPathBrush for both horzStripe w:shd (pattern={has_pattern}) and a:gradFill shape (linear={has_linear})"
    );
    let _ = (Rgba8::WHITE, RgbColor::new(0, 0, 0));
}

#[test]
fn drawingml_rich_strokes_multi_subpath_custgeom_effects_and_arrowheads_paint() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1371600" cy="914400"/>
                                <wp:docPr id="10" name="MultiSubpathShape"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="1371600" cy="914400"/></a:xfrm>
                                                <a:custGeom>
                                                    <a:pathLst>
                                                        <a:path w="100" h="100" fill="lighten">
                                                            <a:moveTo><a:pt x="0" y="50"/></a:moveTo>
                                                            <a:arcTo wR="50" hR="50" stAng="10800000" swAng="5400000"/>
                                                            <a:lnTo><a:pt x="100" y="50"/></a:lnTo>
                                                            <a:lnTo><a:pt x="100" y="100"/></a:lnTo>
                                                            <a:close/>
                                                        </a:path>
                                                        <a:path w="100" h="100" fill="darken" stroke="0">
                                                            <a:moveTo><a:pt x="10" y="10"/></a:moveTo>
                                                            <a:lnTo><a:pt x="40" y="10"/></a:lnTo>
                                                            <a:lnTo><a:pt x="40" y="40"/></a:lnTo>
                                                            <a:close/>
                                                        </a:path>
                                                        <a:path w="100" h="100" fill="none">
                                                            <a:moveTo><a:pt x="10" y="80"/></a:moveTo>
                                                            <a:lnTo><a:pt x="90" y="80"/></a:lnTo>
                                                        </a:path>
                                                    </a:pathLst>
                                                </a:custGeom>
                                                <a:solidFill><a:srgbClr val="336699"/></a:solidFill>
                                                <a:ln w="50800" cap="rnd" cmpd="thickThin">
                                                    <a:gradFill>
                                                        <a:gsLst>
                                                            <a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs>
                                                            <a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs>
                                                        </a:gsLst>
                                                        <a:lin ang="0"/>
                                                    </a:gradFill>
                                                    <a:custDash><a:ds d="300000" sp="150000"/></a:custDash>
                                                    <a:bevel/>
                                                </a:ln>
                                                <a:effectLst>
                                                    <a:outerShdw blurRad="38100" dist="25400" dir="2700000"><a:srgbClr val="000000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw>
                                                    <a:innerShdw blurRad="25400" dist="12700" dir="0"><a:srgbClr val="000000"><a:alpha val="35000"/></a:srgbClr></a:innerShdw>
                                                    <a:glow rad="50800"><a:srgbClr val="FFAA00"><a:alpha val="60000"/></a:srgbClr></a:glow>
                                                    <a:reflection blurRad="12700" stA="50000" endA="0" dist="12700" sy="-100000"/>
                                                    <a:softEdge rad="25400"/>
                                                    <a:blur rad="12700"/>
                                                </a:effectLst>
                                                <a:scene3d><a:camera prst="orthographicFront"/><a:lightRig rig="threePt" dir="t"/></a:scene3d>
                                                <a:sp3d extrusionH="38100"><a:bevelT w="19050" h="19050" prst="circle"/></a:sp3d>
                                            </wps:spPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="457200"/>
                                <wp:docPr id="11" name="PatternLineArrow"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                                <a:prstGeom prst="line"><a:avLst/></a:prstGeom>
                                                <a:ln w="38100" cmpd="tri">
                                                    <a:pattFill prst="smGrid">
                                                        <a:fgClr><a:srgbClr val="008800"/></a:fgClr>
                                                        <a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr>
                                                    </a:pattFill>
                                                    <a:tailEnd type="triangle" w="med" len="med"/>
                                                </a:ln>
                                            </wps:spPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, "dot.png", solid_png_bytes(4, 4, [0, 0, 255, 255]));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let cmds = &painted[0].commands;

    assert!(
        cmds.iter().any(|c| matches!(c, DisplayCommand::PushLayer { blur_radius_pt, .. } if *blur_radius_pt > 0.0)),
        "expected blurred PushLayer from effectLst shadows/glow/softEdge/blur"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathBrush(cmd)
                if matches!(cmd.style.brush, PaintBrush::LinearGradient { .. })
                    && cmd.style.custom_dash.as_ref().is_some_and(|(segs, _)| !segs.is_empty())
        )),
        "expected gradient + custDash StrokePathBrush"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathBrush(cmd) if matches!(cmd.style.brush, PaintBrush::Pattern { .. })
        )),
        "expected pattern StrokePathBrush for pattFill stroke"
    );
    assert!(
        cmds.iter()
            .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
            .count()
            >= 3,
        "expected FillPath commands for multi-subpath custGeom + arrowhead"
    );
}

#[test]
fn fix_round1_rotated_grouped_dml_txbody_warp_media_order_and_pattern_diag() {
    use rocx_contracts::FidelityDiagnosticKind;
    use rocx_paint_ir::painter::paint_document_layout_with_diagnostics;

    const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}" xmlns:wpg="{WPG_NS}" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="401" name="RotGrpWordArt"/>
                                <a:graphic><a:graphicData uri="{WPG_NS}"><wpg:wgp>
                                    <wpg:cNvGrpSpPr/>
                                    <wpg:grpSpPr>
                                        <a:xfrm rot="5400000">
                                            <a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/>
                                            <a:chOff x="0" y="0"/><a:chExt cx="1828800" cy="914400"/>
                                        </a:xfrm>
                                    </wpg:grpSpPr>
                                    <wps:wsp>
                                        <wps:cNvPr id="1" name="DmlWarpBox"/>
                                        <wps:spPr>
                                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm>
                                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                            <a:ln w="25400">
                                                <a:pattFill prst="unknownPattern99">
                                                    <a:fgClr><a:srgbClr val="000000"/></a:fgClr>
                                                    <a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr>
                                                </a:pattFill>
                                            </a:ln>
                                        </wps:spPr>
                                        <wps:txBody>
                                            <a:bodyPr><a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp></a:bodyPr>
                                            <a:p><a:r><a:rPr sz="1600"/><a:t>WarpedGroupText</a:t></a:r></a:p>
                                        </wps:txBody>
                                    </wps:wsp>
                                    <pic:pic>
                                        <pic:nvPicPr><pic:cNvPr id="3" name="PlainGrpPic"/><pic:cNvPicPr/></pic:nvPicPr>
                                        <pic:blipFill><a:blip r:embed="rIdMedia"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                                        <pic:spPr>
                                            <a:xfrm><a:off x="0" y="457200"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                            <a:solidFill><a:srgbClr val="00AA88"/></a:solidFill>
                                        </pic:spPr>
                                    </pic:pic>
                                </wpg:wgp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="914400"/>
                                <wp:docPr id="402" name="FramedPic"/>
                                <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>
                                    <pic:nvPicPr><pic:cNvPr id="2" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr>
                                    <pic:blipFill><a:blip r:embed="rIdMedia"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                                    <pic:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                        <a:solidFill><a:srgbClr val="FFCC00"/></a:solidFill>
                                        <a:ln w="25400" cap="rnd"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln>
                                    </pic:spPr>
                                </pic:pic></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );

    let pkg = build_pkg(&doc_xml, "dot.png", solid_png_bytes(4, 4, [0, 0, 255, 255]));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let rocx_layout::BlockBox::Paragraph(first_para) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected first paragraph");
    };
    let grouped_db = first_para.lines[0]
        .spacers
        .iter()
        .find_map(|s| match &s.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .expect("grouped drawing");
    assert!(
        grouped_db.diagram_shapes[0].text_warp.is_some(),
        "grouped <wps:txBody><a:bodyPr><a:prstTxWarp> must preserve text_warp"
    );
    assert!(
        grouped_db.diagram_shapes[1].style_extras.is_none()
            && grouped_db.diagram_shapes[1].image.is_some()
            && grouped_db.diagram_shapes[1].fill_color.is_some(),
        "grouped plain pic:pic should carry image + fill_color with style_extras == None"
    );
    let (pages, _sem, diag) =
        paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint");
    let cmds = &pages[0].commands;

    let push_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::PushTransform(_)))
        .expect("PushTransform");
    let pop_idx = cmds[push_idx + 1..]
        .iter()
        .position(|c| matches!(c, DisplayCommand::PopTransform))
        .map(|o| push_idx + 1 + o)
        .expect("PopTransform");
    assert!(
        cmds[push_idx + 1..pop_idx].iter().any(|c| matches!(
            c,
            DisplayCommand::FillPath { .. } | DisplayCommand::FillPathBrush(_)
        )),
        "warped grouped DML txBody must emit FillPath/FillPathBrush inside PushTransform..PopTransform"
    );
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. })),
        "WarpedGroupText must be painted as warped paths rather than unwarped DrawGlyphRun"
    );
    assert!(
        diag.entries()
            .iter()
            .any(|e| e.kind == FidelityDiagnosticKind::UnsupportedFillPattern),
        "unknown stroke pattern in diagram_shapes must record UnsupportedFillPattern"
    );

    // Media ordering: grouped plain pic fill before its DrawImage, and standalone FramedPic fill before / stroke after its DrawImage.
    let img_indices: Vec<usize> = cmds
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| matches!(c, DisplayCommand::DrawImage { .. }).then_some(idx))
        .collect();
    assert_eq!(
        img_indices.len(),
        2,
        "expected grouped pic + standalone FramedPic DrawImage commands"
    );
    let grp_img_idx = img_indices[0];
    let grp_fill_before = cmds[..grp_img_idx].iter().any(
        |c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(0x00, 0xAA, 0x88)),
    );
    assert!(
        grp_fill_before,
        "grouped plain pic:pic without style_extras must emit solid FillRect before its DrawImage"
    );
    let img_idx = img_indices[1];
    let fill_before = cmds[..img_idx]
        .iter()
        .any(|c| matches!(c, DisplayCommand::FillPath { color, .. } if *color == Rgba8::rgb(0xFF, 0xCC, 0x00)));
    let stroke_after = cmds[img_idx + 1..]
        .iter()
        .any(|c| matches!(c, DisplayCommand::StrokePathBrush(_)));
    assert!(
        fill_before && stroke_after,
        "expected shape background fill before DrawImage and stroke border after DrawImage (fill_before={fill_before}, stroke_after={stroke_after})"
    );
}

#[test]
fn task34_vml_primitives_groups_pattern_fill_and_body_wordart_paint_cleanly() {
    let doc_xml = format!(
        r##"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:pict>
                            <v:shapetype id="_x0000_t156" o:spt="156" path="m@0,c@1@2@3@4@5@6e"/>
                            <v:shape id="WaveWordArt" type="#_x0000_t156" style="width:220pt;height:70pt;rotation:10" fillcolor="#114488" strokecolor="#CC2200" strokeweight="1pt">
                                <v:fill type="gradient" color2="#66AAFF" angle="90"/>
                                <v:textpath style="font-family:&quot;Arial&quot;;font-size:24pt;font-weight:bold" string="WAVE ART"/>
                            </v:shape>
                        </w:pict>
                    </w:r>
                    <w:r>
                        <w:pict>
                            <v:rect style="width:80pt;height:40pt" fillcolor="#224466" stroked="f">
                                <v:fill type="pattern" r:id="rIdMedia" color2="#EEF4FF"/>
                            </v:rect>
                        </w:pict>
                    </w:r>
                    <w:r>
                        <w:pict>
                            <v:group style="width:120pt;height:60pt" coordsize="120,60">
                                <v:line from="0,30" to="120,30" strokecolor="#000000" strokeweight="2pt">
                                    <v:stroke dashstyle="dash" endarrow="block"/>
                                </v:line>
                                <v:oval style="left:10;top:10;width:30;height:30" fillcolor="#FFAA00" strokecolor="#332200"/>
                            </v:group>
                        </w:pict>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"##
    );

    let pkg = build_pkg(&doc_xml, "pat.png", solid_png_bytes(4, 4, [0, 0, 0, 255]));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let cmds = &pages[0].commands;

    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::PushTransform(_))),
        "rotated body WordArt must emit PushTransform"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::FillPathBrush(_))),
        "VML gradient WordArt and VML pattern fill must emit FillPathBrush"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::StrokePathBrush(_))),
        "VML stroke dash/outline must emit StrokePathBrush"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "VML group oval + arrowhead must emit FillPath"
    );
}

#[test]
#[ignore = "requires local ../rocx-data/test-corpus fixtures"]
fn task34_real_corpus_vml_docx_fixtures_layout_and_paint_cleanly() {
    let corpus = std::env::var_os("ROCX_CORPUS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../rocx-data/test-corpus")
        });
    let fixtures = [
        "WordArt.docx",
        "vml-adjustments.docx",
        "tdf137678_testVmlLineShapeMirroredY.docx",
        "tdf137765_testVmlLineShapeRotated.docx",
        "tdf97517_testVmlLineShapeMirroredX.docx",
        "tdf129888vml.docx",
        "tdf41466_testVmlShapeWithTextbox.docx",
        "clearing-break-with-fly.docx",
        "FDO76248.docx",
        "LineStyle_DashType_VML.docx",
        "tdf87569_vml.docx",
        "fdo75722-vml.docx",
    ];
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    for name in fixtures {
        let path = corpus.join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("open corpus docx");
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(!layout.pages.is_empty(), "{name}: expected >= 1 page");
        let painted =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
        assert!(!painted.is_empty(), "{name}: expected painted pages");
    }
}

#[test]
fn task34_fix1_vml_pattern_subpaths_arc_and_rotated_group_image_rect() {
    let doc_xml = format!(
        r##"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:pict>
                            <v:arc style="width:80pt;height:80pt" startAngle="0" endAngle="90" filled="t" fillcolor="#112233" strokecolor="#445566">
                                <v:fill type="pattern" r:id="rIdMedia" color2="#FFFFFF"/>
                            </v:arc>
                        </w:pict>
                    </w:r>
                    <w:r>
                        <w:pict>
                            <v:shape style="width:80pt;height:40pt" coordsize="80,40" path="m0,0 l60,0 l60,40 x nf e m0,0 l30,0 l30,40 x e" fillcolor="#112233" stroked="f">
                                <v:fill type="pattern" r:id="rIdMedia" color2="#FFFFFF"/>
                            </v:shape>
                        </w:pict>
                    </w:r>
                    <w:r>
                        <w:pict>
                            <v:group style="width:120pt;height:80pt" coordsize="120,80">
                                <v:shape style="left:20;top:20;width:40;height:20;rotation:45" fillcolor="#DDEEFF" strokecolor="#112233">
                                    <v:imagedata r:id="rIdMedia"/>
                                </v:shape>
                            </v:group>
                        </w:pict>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"##
    );

    let pkg = build_pkg(&doc_xml, "pat.png", solid_png_bytes(4, 4, [0, 0, 0, 255]));
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let cmds = &pages[0].commands;

    let brush_fills: Vec<_> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::FillPathBrush(b) => Some(b),
            _ => None,
        })
        .collect();
    // Exactly 2 pattern FillPathBrush commands: 1 for v:arc pie wedge (not open arc), 1 for 2nd subpath of v:shape (not nf 1st subpath).
    assert_eq!(
        brush_fills.len(),
        2,
        "must skip ShapePathFillMode::None subpaths for VmlPatternImage"
    );

    let draw_img = cmds
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawImage { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("grouped rotated DrawImage");
    assert!((draw_img.width() - 40.0).abs() < 1e-3);
    assert!((draw_img.height() - 20.0).abs() < 1e-3);
}
