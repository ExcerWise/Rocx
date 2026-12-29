#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{DocumentViewMode, NodeId, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontKey, FontRegistry, GlyphSynthesis, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, CompatibilityModeClass, DocumentLayout, LayoutOptions, LineBox, PageLayout,
    ParagraphBox, RgbColor, SectionColumnBox, SelectionRect, TabLeaderBox, TabStopLeader,
    layout_document_full,
};
use rocx_paint_ir::PaintError;
use rocx_paint_ir::images::{decode_raster_image, translate_svg_to_commands};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, Rgba8, StrokeDash};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
    write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const V_NS: &str = "urn:schemas-microsoft-com:vml";

fn solid_png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode test png");
    out
}

fn build_test_pkg(
    doc_xml: &str,
    hdr_xml: &str,
    png_bytes: Vec<u8>,
    svg_bytes: Vec<u8>,
) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/img.png"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/></Relationships>"#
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
    parts.insert("word/header1.xml".to_owned(), hdr_xml.as_bytes().to_vec());
    parts.insert("word/media/img.png".to_owned(), png_bytes);
    parts.insert("word/media/vec.svg".to_owned(), svg_bytes);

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
fn paint_emits_svg_raster_watermark_math_and_optional_squiggles() {
    let png_bytes = solid_png_bytes(8, 8, [220, 40, 40, 255]);
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
        <g opacity="0.5" transform="translate(10, 5)">
            <rect x="0" y="0" width="80" height="30" fill="#224488" stroke="#112233" stroke-width="2" stroke-dasharray="4 2"/>
            <image href="https://blocked.example/remote.png" x="0" y="0" width="10" height="10"/>
        </g>
    </svg>"##
    .to_vec();

    let hdr_xml = format!(
        r##"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{V_NS}" xmlns:r="{R_NS}">
            <w:p><w:r><w:pict>
                <v:shape id="PowerPlusWaterMarkObject1"
                    style="position:absolute;margin-left:0;margin-top:0;width:400pt;height:100pt;rotation:315;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin"
                    fillcolor="#C0C0C0" stroked="f">
                    <v:fill opacity=".5"/>
                    <v:textpath style="font-family:&quot;Calibri&quot;;font-size:36pt" string="DRAFT"/>
                </v:shape>
            </w:pict></w:r></w:p>
        </w:hdr>"##
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}" xmlns:m="{OMML_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:pBdr><w:bottom w:val="dashed" w:sz="12" w:space="4" w:color="336699"/></w:pBdr></w:pPr>
                    <w:r><w:t xml:space="preserve">Hello zyxqwert </w:t></w:r>
                    <m:oMath><m:f><m:num><m:r><m:t>x</m:t></m:r></m:num><m:den><m:r><m:t>y</m:t></m:r></m:den></m:f></m:oMath>
                </w:p>
                <w:p>
                    <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="RasterPng"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Png"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="2" name="VectorSvg"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="Svg"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );

    let pkg = build_test_pkg(&doc_xml, &hdr_xml, png_bytes, svg_bytes);
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout");

    assert!(
        !layout.pages[0].watermarks.is_empty(),
        "precondition: watermark extracted"
    );

    let opts_with_squiggles = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: vec![SelectionRect {
            page_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 140.0, 86.0),
        }],
        paper_color: Rgba8::WHITE,
        ..PaintOptions::default()
    };
    let pages_with = paint_document_layout(&layout, &pkg, &fonts, &opts_with_squiggles)
        .expect("paint with squiggles");
    assert_eq!(pages_with.len(), 1);
    let cmds = &pages_with[0].commands;

    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. })),
        "must emit DrawImage for raster PNG"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::StrokePathStyled { .. })),
        "must emit StrokePathStyled for dashed borders / SVG dashed stroke"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "must emit FillPath for SVG vector rect"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::PushTransform(_))),
        "must emit PushTransform for watermark/SVG/drawing transforms"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity(_))),
        "must emit PushOpacity for watermark/SVG opacity"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
        )),
        "must emit glyph runs for text, watermark, and OMML math"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
        "must emit SpellSquiggle when include_proofing_squiggles=true"
    );

    let opts_no_squiggles = PaintOptions {
        include_proofing_squiggles: false,
        ..opts_with_squiggles
    };
    let pages_without = paint_document_layout(&layout, &pkg, &fonts, &opts_no_squiggles)
        .expect("paint without squiggles");
    assert!(
        !pages_without[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
        "must NOT emit SpellSquiggle when include_proofing_squiggles=false"
    );
}

#[test]
fn rejects_dtd_svg_oversized_png_and_external_relationships() {
    // 1. SVG with DOCTYPE / ENTITY DTD declaration must fail offline XML parse.
    let xxe_svg = br#"<?xml version="1.0"?>
        <!DOCTYPE svg [<!ENTITY ex SYSTEM "file:///etc/passwd">]>
        <svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    let err = translate_svg_to_commands(
        xxe_svg,
        kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        0.0,
        false,
        false,
    )
    .expect_err("DTD SVG must be rejected");
    assert!(matches!(err, PaintError::InvalidSvg(_)), "got {err:?}");

    // 2. Oversized PNG IHDR header (> MAX_IMAGE_DIMENSION_PX) must fail before pixel allocation.
    let mut bomb_png = Vec::from(*b"\x89PNG\r\n\x1a\n");
    bomb_png.extend_from_slice(&13_u32.to_be_bytes());
    let mut ihdr = Vec::from(*b"IHDR");
    ihdr.extend_from_slice(&40_000_u32.to_be_bytes());
    ihdr.extend_from_slice(&40_000_u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    bomb_png.extend_from_slice(&ihdr);
    bomb_png.extend_from_slice(&0_u32.to_be_bytes());
    let bomb_err = decode_raster_image(&bomb_png).expect_err("oversized PNG must be rejected");
    assert!(
        matches!(
            bomb_err,
            PaintError::ImageLimitExceeded(_) | PaintError::InvalidRasterImage(_)
        ),
        "got {bomb_err:?}"
    );

    // 3. Double borders, tab leaders, double strikethrough, and hidden runs (`w:vanish`).
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p>
                    <w:pPr>
                        <w:pBdr><w:top w:val="double" w:sz="18" w:space="2" w:color="112233"/></w:pBdr>
                        <w:tabs><w:tab w:val="right" w:leader="dot" w:pos="4320"/></w:tabs>
                    </w:pPr>
                    <w:r><w:rPr><w:dstrike/></w:rPr><w:t>Strike</w:t></w:r>
                    <w:r><w:rPr><w:vanish/></w:rPr><w:t>SECRET_VANISHED</w:t></w:r>
                    <w:r><w:tab/></w:r>
                    <w:r><w:t>End</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_test_pkg(
        &doc_xml,
        &format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#),
        solid_png_bytes(2, 2, [0, 0, 0, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#.to_vec(),
    );
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let cmds = &painted[0].commands;
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Double,
                ..
            }
        )),
        "double paragraph border / double strike must emit StrokeDash::Double"
    );
    let glyph_runs: usize = cmds
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
            )
        })
        .count();
    assert_eq!(
        glyph_runs, 3,
        "must paint Strike + tab leader + End only, omitting w:vanish run (got {glyph_runs})"
    );

    // 4. External relationship (`TargetMode="External"`) on DrawingBox must be rejected offline.
    let ext_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p>
                    <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="9" name="Ext"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="9" name="Ext"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdExt"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let ext_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdExt" Type="{REL_TYPE_IMAGE}" Target="https://evil.example/track.png" TargetMode="External"/></Relationships>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let ext_parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            ext_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), ext_doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ];
    let ext_zip = write_zip_deterministic(&ext_parts).expect("zip");
    let ext_pkg = OoxmlPackage::from_bytes(&ext_zip, &ResourceLimits::DEFAULT)
        .expect("open ext pkg")
        .0;
    let ext_layout = layout_document_full(&ext_pkg, &measurer, None, &LayoutOptions::default())
        .expect("ext layout");
    let ext_err = paint_document_layout(&ext_layout, &ext_pkg, &fonts, &PaintOptions::default())
        .expect_err("external image relationship must fail");
    assert!(
        matches!(ext_err, PaintError::ExternalRelationshipRejected { .. }),
        "expected ExternalRelationshipRejected, got {ext_err:?}"
    );
}

#[test]
fn paints_rotated_shapes_without_double_transform_baseline_shifts_wave_underlines_tables_and_notes()
{
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));

    let png_bytes = solid_png_bytes(4, 4, [10, 180, 90, 255]);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Footnote body</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t xml:space="preserve"> Endnote body</w:t></w:r></w:p></w:endnote>
        </w:endnotes>"#
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r><w:t>Norm</w:t></w:r>
                    <w:r><w:rPr><w:vertAlign w:val="superscript"/><w:u w:val="single"/></w:rPr><w:t>Sup</w:t></w:r>
                    <w:r><w:rPr><w:vertAlign w:val="subscript"/><w:strike/></w:rPr><w:t>Sub</w:t></w:r>
                    <w:r><w:footnoteReference w:id="1"/></w:r>
                    <w:r><w:endnoteReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:u w:val="wave"/></w:rPr><w:t>Wave1</w:t></w:r>
                    <w:r><w:rPr><w:u w:val="wavyHeavy"/></w:rPr><w:t>Wave2</w:t></w:r>
                    <w:r><w:rPr><w:u w:val="wavyDouble"/></w:rPr><w:t>Wave3</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="RotShape"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                            <wps:wsp><wps:cNvSpPr/><wps:spPr>
                                <a:xfrm rot="5400000" flipH="1"><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                <a:solidFill><a:srgbClr val="336699"/></a:solidFill>
                                <a:ln w="12700"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln>
                            </wps:spPr></wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="BareRotPic"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm rot="5400000" flipH="1"><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                </w:p>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                    <w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="FFEEAA"/></w:tcPr><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>CellB</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/img.png"/></Relationships>"#
    );
    let parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ("word/media/img.png".to_owned(), png_bytes.as_slice()),
    ];
    let zip = write_zip_deterministic(&parts).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint");
    let cmds = &painted[0].commands;

    // 1. Wave underlines must NOT emit SpellSquiggle; instead emit printable StrokePath waves.
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
        "Wave/WavyHeavy/WavyDouble underlines must NOT emit SpellSquiggle when squiggles are disabled"
    );
    let wave_strokes: Vec<f64> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokePath { path, width_pt, .. } if path.elements().len() > 2 => {
                Some(*width_pt)
            }
            _ => None,
        })
        .collect();
    assert!(
        wave_strokes.len() >= 4,
        "expected printable wave StrokePath commands for Wave (1) + WavyHeavy (1) + WavyDouble (2), got {}",
        wave_strokes.len()
    );

    // 2. Rotated `<wps:wsp>` emits FillPath/StrokePath WITHOUT wrapping PushTransform (no double transform),
    //    and bare `<pic:pic>` emits exactly ONE PushTransform (for the raster image only).
    let push_transforms = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushTransform(_)))
        .count();
    let pop_transforms = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopTransform))
        .count();
    assert_eq!(
        push_transforms, 1,
        "only the rotated raster DrawImage needs PushTransform"
    );
    assert_eq!(pop_transforms, 1);

    let shape_fill_idx = cmds
        .iter()
        .position(|c| {
            matches!(
                c,
                DisplayCommand::FillPath { color, .. } if *color == Rgba8::rgb(0x33, 0x66, 0x99)
            )
        })
        .expect("shape FillPath emitted");
    assert!(
        !matches!(
            cmds.get(shape_fill_idx.saturating_sub(1)),
            Some(DisplayCommand::PushTransform(_))
        ),
        "DrawingBox::vector_path must not be wrapped in PushTransform"
    );

    // 3. Superscript & subscript glyph Y coordinates shifted relative to Normal baseline.
    let glyph_ys: Vec<f32> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::DrawGlyphRun { glyphs, .. }
            | DisplayCommand::DrawGlyphRunStyled { glyphs, .. } => glyphs.first().map(|g| g.y),
            _ => None,
        })
        .collect();
    // glyph_ys[0]=Norm, [1]=Sup, [2]=Sub, ...
    assert!(
        glyph_ys[1] < glyph_ys[0],
        "superscript must render above normal baseline"
    );
    assert!(
        glyph_ys[2] > glyph_ys[0],
        "subscript must render below normal baseline"
    );

    // 4. Table shading + footnotes/endnotes present.
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(0xFF, 0xEE, 0xAA)
        )),
        "table cell shading FillRect must be emitted"
    );
    assert!(
        glyph_ys.len() >= 9,
        "expected body + wave + table + footnote + endnote runs"
    );
}

#[test]
fn svg_security_and_empty_clip_path_and_multibyte_prolog_detection() {
    // 1. Mixed CSS url(#c) followed by external url(https://...) MUST be rejected.
    let mixed_attr_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
        <clipPath id="c"><rect width="20" height="20"/></clipPath>
        <rect width="40" height="40" style="clip-path:url(#c); fill:url(https://evil.example/a.svg)"/>
    </svg>"#;
    let err_attr = translate_svg_to_commands(
        mixed_attr_svg,
        kurbo::Rect::new(0.0, 0.0, 50.0, 50.0),
        0.0,
        false,
        false,
    )
    .expect_err("mixed inline CSS external url() must fail");
    assert!(matches!(err_attr, PaintError::InvalidSvg(_)));

    let mixed_style_tag = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
        <style>.a { clip-path: url(#c); fill: url('http://evil.example/b.svg'); }</style>
        <clipPath id="c"><rect width="20" height="20"/></clipPath>
        <rect class="a" width="40" height="40"/>
    </svg>"#;
    let err_style = translate_svg_to_commands(
        mixed_style_tag,
        kurbo::Rect::new(0.0, 0.0, 50.0, 50.0),
        0.0,
        false,
        false,
    )
    .expect_err("mixed <style> external url() must fail");
    assert!(matches!(err_style, PaintError::InvalidSvg(_)));

    // 2. Empty/zero-area <clipPath> must NOT emit unclipped FillPath.
    let empty_clip_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
        <defs><clipPath id="empty"><rect x="0" y="0" width="0" height="10"/></clipPath></defs>
        <g clip-path="url(#empty)"><rect x="0" y="0" width="50" height="50" fill="#FF0000"/></g>
    </svg>"##;
    let empty_cmds = translate_svg_to_commands(
        empty_clip_svg,
        kurbo::Rect::new(0.0, 0.0, 50.0, 50.0),
        0.0,
        false,
        false,
    )
    .expect("empty clip SVG succeeds");
    assert!(
        !empty_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "empty <clipPath> group must emit zero unclipped FillPath commands"
    );

    // 3. External <image href="https://..."> must emit zero DrawImage commands while rendering safe rect.
    let ext_img_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
        <image href="https://blocked.example/remote.png" x="0" y="0" width="40" height="40"/>
        <rect x="2" y="2" width="10" height="10" fill="#00AA44"/>
    </svg>"##;
    let ext_cmds = translate_svg_to_commands(
        ext_img_svg,
        kurbo::Rect::new(0.0, 0.0, 40.0, 40.0),
        0.0,
        false,
        false,
    )
    .expect("external image SVG parses safely");
    assert!(
        !ext_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. })),
        "external <image> href must never emit DrawImage"
    );
    assert!(
        ext_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "safe sibling rect still renders"
    );
}

#[test]
fn rejected_svg_blip_falls_back_to_raster_png_while_valid_svg_paints_vectors() {
    let png_bytes = solid_png_bytes(8, 8, [15, 160, 220, 255]);
    let dtd_svg = br#"<?xml version="1.0"?>
        <!DOCTYPE svg [<!ENTITY lol "lol">]>
        <svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="red"/></svg>"#;
    let good_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
        <rect x="2" y="2" width="36" height="36" fill="#22AA44"/>
    </svg>"##;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}">
            <w:body>
                <w:p>
                    <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="BadSvgFallback"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="BadSvg"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rIdBadSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="GoodSvgVector"/>
                        <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                            <pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="GoodSvg"/><pic:cNvPicPr/></pic:nvPicPr>
                            <pic:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rIdGoodSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                            <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/fallback.png"/><Relationship Id="rIdBadSvg" Type="{REL_TYPE_IMAGE}" Target="media/bad.svg"/><Relationship Id="rIdGoodSvg" Type="{REL_TYPE_IMAGE}" Target="media/good.svg"/></Relationships>"#
    );
    let parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/media/fallback.png".to_owned(), png_bytes.as_slice()),
        ("word/media/bad.svg".to_owned(), dtd_svg.as_slice()),
        ("word/media/good.svg".to_owned(), good_svg.as_slice()),
    ];
    let zip = write_zip_deterministic(&parts).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default())
        .expect("rejected svgBlip must fall back to valid PNG without PaintError::InvalidSvg");
    let cmds = &painted[0].commands;
    let draw_images = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::DrawImage { .. }))
        .count();
    let vector_fills = cmds
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::FillPath { color, .. } if *color == Rgba8::rgb(0x22, 0xAA, 0x44)
            )
        })
        .count();
    assert_eq!(
        draw_images, 1,
        "only the rejected-SVG drawing must fall back to DrawImage"
    );
    assert_eq!(
        vector_fills, 1,
        "valid svgBlip must paint as vector SVG FillPath"
    );
}

#[test]
fn skips_nan_tab_leader_font_size_and_empty_parent_nested_clip_path() {
    // 1. TabLeaderBox with NaN font_size_pt must not emit DrawGlyphRun / DrawGlyphRunStyled.
    let part_id = PartId::new("word/document.xml").expect("part");
    let nan_tl = TabLeaderBox {
        rect: kurbo::Rect::new(72.0, 72.0, 240.0, 86.0),
        baseline_y_pt: 84.0,
        leader: TabStopLeader::Dot,
        leader_char: '.',
        offset_pt: 2.0,
        advance_pt: 4.0,
        glyph_count: 10,
        font_key: FontKey(1),
        font_size_pt: f32::NAN,
        synthesis: GlyphSynthesis::default(),
        glyph_id: 17,
        color: RgbColor::new(0, 0, 0),
    };
    let line = LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(72.0, 72.0, 240.0, 86.0),
        baseline_y_pt: 84.0,
        ascent_pt: 10.0,
        descent_pt: 3.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 0,
        runs: Arc::from([]),
        spacers: Arc::from([]),
        list_bullet_image: None,
        tab_leaders: Arc::from([nan_tl]),
        shadings: Arc::from([]),
        inline_borders: Arc::from([]),
        proof_squiggles: Arc::from([]),
        language_spans: Arc::from([]),
        formatting_marks: Arc::from([]),
        has_change_bar: false,
        change_bar_author_color: None,
        vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
    };
    let para = ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: NodeId(1),
        style_id: None,
        rect: kurbo::Rect::new(72.0, 72.0, 240.0, 86.0),
        content_rect: kurbo::Rect::new(72.0, 72.0, 240.0, 86.0),
        utf16_len: 0,
        is_rtl: false,
        empty_line_height_pt: 14.0,
        empty_baseline_y_pt: 11.0,
        empty_caret_x_pt: 72.0,
        lines: Arc::from([line]),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        proof_spans: Arc::from([]),
        proof_squiggles: Arc::from([]),
        space_before_collapsed_pt: 0.0,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: false,
        keep_lines: false,
        page_break_before: false,
        vertical_mode: Default::default(),
        sdt_controls: Arc::from([]),
        redacted: false,
    };
    let page = PageLayout {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: Arc::from("1"),
        section_index: 0,
        section_page_index: 0,
        section_page_count: 1,
        width_pt: 612.0,
        height_pt: 792.0,
        content_rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
        is_blank_filler: false,
        columns: Arc::from([SectionColumnBox {
            column_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 540.0, 720.0),
            blocks: Arc::from([BlockBox::Paragraph(Arc::new(para))]),
        }]),
        column_separators: Arc::from([]),
        headers: Arc::from([]),
        footers: Arc::from([]),
        watermarks: Arc::from([]),
        footnotes: Arc::from([]),
        endnotes: Arc::from([]),
        note_separators: Arc::from([]),
        note_separator_blocks: Arc::from([]),
        page_borders: Arc::from([]),
        page_borders_in_front: true,
        paper_tray_id: None,
        forms_protected: false,
        floating_anchors: Arc::from([]),
        comment_highlights: Vec::new(),
        comment_anchors: Vec::new(),
        comment_balloons: Vec::new(),
        author_colors: BTreeMap::new(),
        line_numbers: Arc::from([]),
        text_direction: rocx_fonts::TextDirection::LrTb,
    };
    let doc_layout = DocumentLayout {
        pages: Arc::from([Arc::new(page)]),
        bookmarks: BTreeMap::new(),
        section_count: 1,
        style_cache_token: [0; 32],
        compat_mode_class: CompatibilityModeClass::Modern,
        toc_entries: Arc::from([]),
        index_entries: Arc::from([]),
        caption_entries: Arc::from([]),
        cited_tags: Arc::from([]),
        markup_mode: rocx_contracts::MarkupViewMode::NoMarkup,
        markup_filter: rocx_contracts::MarkupFilter::default(),
        view_mode: DocumentViewMode::PrintLayout,
        viewport_width_pt: None,
        paragraph_composer: rocx_contracts::ParagraphComposerMode::Greedy,
        page_background: None,
        query_index: Default::default(),
        mail_merge_skipped: false,
    };
    let empty_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
    );
    let pkg = build_test_pkg(
        &empty_doc,
        &format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#),
        solid_png_bytes(2, 2, [0, 0, 0, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#.to_vec(),
    );
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let painted =
        paint_document_layout(&doc_layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    assert!(
        !painted[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
        )),
        "NaN TabLeaderBox font_size_pt must be skipped without emitting glyph run"
    );

    // 2. Non-empty <clipPath> clipped by an empty parent <clipPath> must intersect to empty.
    let nested_empty_clip_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
        <defs>
            <clipPath id="emptyParent"><rect x="0" y="0" width="0" height="20"/></clipPath>
            <clipPath id="nonEmptyChild" clip-path="url(#emptyParent)"><rect x="0" y="0" width="40" height="40"/></clipPath>
        </defs>
        <g clip-path="url(#nonEmptyChild)"><rect x="0" y="0" width="50" height="50" fill="#FF0000"/></g>
    </svg>"##;
    let cmds = translate_svg_to_commands(
        nested_empty_clip_svg,
        kurbo::Rect::new(0.0, 0.0, 50.0, 50.0),
        0.0,
        false,
        false,
    )
    .expect("nested empty parent clip translates cleanly");
    assert!(
        !cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "nested clipPath with empty parent must emit zero FillPath commands"
    );
}

#[test]
fn web_and_draft_modes_suppress_page_borders_and_watermarks() {
    let hdr_xml = format!(
        r##"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{V_NS}">
            <w:p><w:r><w:pict>
                <v:shape id="PowerPlusWaterMarkObject1"
                    style="position:absolute;margin-left:0;margin-top:0;width:400pt;height:100pt;rotation:315"
                    fillcolor="#C0C0C0" stroked="f">
                    <v:textpath string="DRAFT" style="font-family:Calibri;font-size:1pt"/>
                </v:shape>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:t>Chrome Header</w:t></w:r></w:p>
        </w:hdr>"##
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}"><w:body>
            <w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="12" w:space="4" w:color="334455" w:shadow="1"/></w:pBdr></w:pPr><w:r><w:t>Body text before break</w:t><w:br w:type="page"/></w:r></w:p>
            <w:p><w:r><w:t>Body text after break</w:t></w:r></w:p>
            <w:sectPr>
                <w:headerReference w:type="default" r:id="rIdHdr"/>
                <w:pgBorders w:offsetFrom="page">
                    <w:top w:val="single" w:sz="18" w:space="12" w:color="AA2222"/>
                    <w:left w:val="single" w:sz="18" w:space="12" w:color="AA2222"/>
                    <w:bottom w:val="single" w:sz="18" w:space="12" w:color="AA2222"/>
                    <w:right w:val="single" w:sz="18" w:space="12" w:color="AA2222"/>
                </w:pgBorders>
                <w:pgSz w:w="12240" w:h="15840"/>
                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
            </w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_test_pkg(
        &doc_xml,
        &hdr_xml,
        solid_png_bytes(4, 4, [0, 0, 0, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#.to_vec(),
    );
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));

    let print_layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("print");
    let print_lists = paint_document_layout(&print_layout, &pkg, &fonts, &PaintOptions::default())
        .expect("paint");

    let has_border_red_stroke = |cmds: &[DisplayCommand]| {
        cmds.iter().any(|c| match c {
            DisplayCommand::StrokePath { color, .. }
            | DisplayCommand::StrokePathStyled { color, .. } => {
                *color == Rgba8::rgb(0xAA, 0x22, 0x22)
            }
            _ => false,
        })
    };
    let has_watermark_cmd = |cmds: &[DisplayCommand]| {
        cmds.iter().any(|c| match c {
            DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. } => {
                *color == Rgba8::rgb(0xC0, 0xC0, 0xC0)
            }
            _ => false,
        })
    };
    let has_border_shadow_stroke = |cmds: &[DisplayCommand]| {
        cmds.iter().any(|c| match c {
            DisplayCommand::StrokePath { color, .. }
            | DisplayCommand::StrokePathStyled { color, .. } => *color == Rgba8::rgba(0, 0, 0, 96),
            _ => false,
        })
    };
    let glyph_run_count = |cmds: &[DisplayCommand]| {
        cmds.iter()
            .filter(|c| {
                matches!(
                    c,
                    DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
                )
            })
            .count()
    };

    assert!(has_border_red_stroke(&print_lists[0].commands));
    assert!(has_watermark_cmd(&print_lists[0].commands));
    assert!(has_border_shadow_stroke(&print_lists[0].commands));

    // Even when painting a layout populated with borders/watermarks/headers, flipping view_mode suppresses them.
    let mut forced_web = print_layout.clone();
    forced_web.view_mode = DocumentViewMode::WebLayout;
    let forced_web_lists =
        paint_document_layout(&forced_web, &pkg, &fonts, &PaintOptions::default())
            .expect("paint forced web");
    assert!(!has_border_red_stroke(&forced_web_lists[0].commands));
    assert!(!has_watermark_cmd(&forced_web_lists[0].commands));
    assert!(!has_border_shadow_stroke(&forced_web_lists[0].commands));
    assert!(
        glyph_run_count(&forced_web_lists[0].commands) < glyph_run_count(&print_lists[0].commands)
    );

    let web_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            view_mode: DocumentViewMode::WebLayout,
            viewport_width_pt: Some(800.0),
            ..LayoutOptions::default()
        },
    )
    .expect("web layout");
    let web_lists = paint_document_layout(&web_layout, &pkg, &fonts, &PaintOptions::default())
        .expect("paint web");
    assert!(!has_border_red_stroke(&web_lists[0].commands));
    assert!(!has_watermark_cmd(&web_lists[0].commands));
    assert!(!has_border_shadow_stroke(&web_lists[0].commands));

    let draft_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            view_mode: DocumentViewMode::Draft,
            ..LayoutOptions::default()
        },
    )
    .expect("draft layout");
    let draft_lists = paint_document_layout(&draft_layout, &pkg, &fonts, &PaintOptions::default())
        .expect("paint draft");
    assert!(!has_border_red_stroke(&draft_lists[0].commands));
    assert!(!has_watermark_cmd(&draft_lists[0].commands));
    assert!(!has_border_shadow_stroke(&draft_lists[0].commands));
    // Draft paints dashed explicit break rule even when show_formatting_marks is false.
    assert!(
        draft_lists[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePath { path, .. } if !path.is_empty()
        )),
        "Draft view must paint dashed page/section break rules even without show_formatting_marks"
    );
}

#[test]
fn ole_and_media_cards_lay_out_and_paint_deterministically() {
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::{
        DisplayCommand, PaintOptions, paint_document_layout, paint_document_layout_with_semantics,
    };
    use rocx_store::ops::media_ole::EmbeddedMediaSpec;
    use rocx_store::{OoxmlPackage, TreeDocOp, TreeDocumentStore};

    let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
    let p0 = store.index().paragraphs()[0];
    store
        .transact([
            TreeDocOp::InsertOleObject {
                paragraph_id: p0,
                offset: 0,
                filename: "sheet.xlsx".to_owned(),
                bytes: b"PK\x03\x04\x14\x00\x00\x00\x08\x00xlsx-test".to_vec(),
                prog_id: None,
                display_as_icon: true,
            },
            TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 1,
                spec: EmbeddedMediaSpec::LocalMedia {
                    filename: "clip.mp4".to_owned(),
                    bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                    label: Some("Launch Clip".to_owned()),
                    width_emu: None,
                    height_emu: None,
                    poster_image: None,
                    anchor: None,
                },
            },
        ])
        .expect("insert ole and media");

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
        .expect("layout");

    let lists_a = paint_document_layout(&layout, store.package(), &fonts, &PaintOptions::default())
        .expect("paint a");
    let lists_b = paint_document_layout(&layout, store.package(), &fonts, &PaintOptions::default())
        .expect("paint b");
    assert_eq!(lists_a[0].content_hash(), lists_b[0].content_hash());

    let (pdf_lists, _sem) = paint_document_layout_with_semantics(
        &layout,
        store.package(),
        &fonts,
        &PaintOptions::default(),
    )
    .expect("paint with semantics");
    assert_eq!(lists_a[0].content_hash(), pdf_lists[0].content_hash());

    let has_fill = lists_a[0]
        .commands
        .iter()
        .any(|c| matches!(c, DisplayCommand::FillPath { .. }));
    let has_stroke = lists_a[0]
        .commands
        .iter()
        .any(|c| matches!(c, DisplayCommand::StrokePath { .. }));
    let has_glyphs = lists_a[0].commands.iter().any(|c| {
        matches!(
            c,
            DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
        )
    });
    assert!(has_fill && has_stroke && has_glyphs);
}

#[test]
fn form_controls_canvas_chrome_placeholder_muting_and_pdf_form_role() {
    use rocx_contracts::FormValidationRule;
    use rocx_paint_ir::semantics::PdfBlockRole;
    use rocx_store::{
        ContentControlKind, ContentControlListItem, ContentControlValue, TreeDocOp,
        TreeDocumentStore,
    };

    fn tree_has_form_role(nodes: &[rocx_paint_ir::PdfSemanticNode]) -> bool {
        nodes
            .iter()
            .any(|n| n.role == PdfBlockRole::Form || tree_has_form_role(&n.children))
    }

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:r><w:t></w:t></w:r></w:p>
                <w:p><w:r><w:t>BadInput</w:t></w:r></w:p>
                <w:tbl>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Gold</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr/>
            </w:body>
        </w:document>"#
    );
    let pkg = build_test_pkg(
        &doc,
        &format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#),
        solid_png_bytes(2, 2, [0, 0, 0, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#.to_vec(),
    );
    let mut store = TreeDocumentStore::new(pkg);
    let paras = store.index().paragraphs().to_vec();
    let created = store
        .transact([
            TreeDocOp::InsertContentControl {
                anchor_id: paras[0],
                range: Some((0, 0)),
                kind: ContentControlKind::PlainText,
                alias: Some("Hint".to_owned()),
                tag: None,
                lock: None,
                placeholder: Some("Enter Email".to_owned()),
                tab_index: Some(1),
                required: false,
                validation: None,
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: paras[1],
                range: Some((0, 8)),
                kind: ContentControlKind::PlainText,
                alias: Some("Validated".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: Some(2),
                required: true,
                validation: Some(FormValidationRule::Email),
                insert_after: true,
            },
            TreeDocOp::InsertContentControl {
                anchor_id: paras[2],
                range: Some((0, 4)),
                kind: ContentControlKind::Dropdown {
                    items: vec![ContentControlListItem {
                        display_text: "Gold".to_owned(),
                        value: "gold".to_owned(),
                    }],
                    combo_box: true,
                },
                alias: Some("Tier".to_owned()),
                tag: None,
                lock: None,
                placeholder: None,
                tab_index: Some(3),
                required: false,
                validation: None,
                insert_after: true,
            },
        ])
        .expect("insert controls")
        .created_nodes;
    let ph_sdt = created[0];
    let _bad_sdt = created[1];
    let combo_sdt = created[2];
    store
        .transact([TreeDocOp::SetContentControlValue {
            sdt_id: created[1],
            value: ContentControlValue::Text("not-an-email".to_owned()),
        }])
        .ok();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(store.package(), &measurer, None, &LayoutOptions::default())
        .expect("layout");

    // 1) Print/PDF default PaintOptions emits zero form chrome borders or chevrons.
    let (print_lists, sems) = rocx_paint_ir::paint_document_layout_with_semantics(
        &layout,
        store.package(),
        &fonts,
        &PaintOptions::default(),
    )
    .expect("print paint");
    let print_no_sem =
        paint_document_layout(&layout, store.package(), &fonts, &PaintOptions::default())
            .expect("print no sem");
    assert_eq!(
        print_lists[0].content_hash(),
        print_no_sem[0].content_hash()
    );
    assert!(tree_has_form_role(&sems[0].blocks));
    let print_strokes = print_lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        .count();
    let print_chevrons = print_lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
        .count();

    // 2) Canvas PaintOptions with show_form_chrome + design mode + focus emits focus/design/error
    // outlines, comboBox chevron, and muted placeholder run color.
    let canvas_opts = PaintOptions {
        show_form_chrome: true,
        form_design_mode: true,
        focused_sdt_id: Some(ph_sdt),
        ..PaintOptions::default()
    };
    let canvas_lists =
        paint_document_layout(&layout, store.package(), &fonts, &canvas_opts).expect("canvas");
    assert_ne!(
        canvas_lists[0].content_hash(),
        print_lists[0].content_hash()
    );
    let canvas_strokes = canvas_lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        .count();
    let canvas_chevrons = canvas_lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
        .count();
    assert!(canvas_strokes > print_strokes);
    assert!(canvas_chevrons > print_chevrons);
    // Error outline color on invalid email control:
    assert!(canvas_lists[0].commands.iter().any(|c| {
        matches!(
            c,
            DisplayCommand::StrokeRect { color, .. } if *color == rocx_paint_ir::Rgba8::rgb(211, 47, 47)
        )
    }));
    // Placeholder muted color present on focused placeholder control:
    assert!(canvas_lists[0].commands.iter().any(|c| {
        matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if color.r == 118 && color.g == 124
        )
    }));
    let _ = combo_sdt;
}

#[test]
fn form_chrome_paints_controls_in_headers_footers_footnotes_and_endnotes() {
    use rocx_store::{CONTENT_TYPE_FOOTER, REL_TYPE_FOOTER};

    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}">
            <w:p>
                <w:sdt>
                    <w:sdtPr>
                        <w:alias w:val="HdrPick"/>
                        <w:dropDownList><w:listItem w:displayText="One" w:value="1"/></w:dropDownList>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>One</w:t></w:r></w:sdtContent>
                </w:sdt>
            </w:p>
        </w:hdr>"#
    );
    let ftr_xml = format!(
        r#"<w:ftr xmlns:w="{WML_NS}">
            <w:p>
                <w:sdt>
                    <w:sdtPr>
                        <w:alias w:val="FtrPick"/>
                        <w:dropDownList><w:listItem w:displayText="Two" w:value="2"/></w:dropDownList>
                    </w:sdtPr>
                    <w:sdtContent><w:r><w:t>Two</w:t></w:r></w:sdtContent>
                </w:sdt>
            </w:p>
        </w:ftr>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
            <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1">
                <w:p>
                    <w:r><w:footnoteRef/></w:r>
                    <w:sdt>
                        <w:sdtPr><w:alias w:val="FnText"/><w:text/></w:sdtPr>
                        <w:sdtContent><w:r><w:t>FnNote</w:t></w:r></w:sdtContent>
                    </w:sdt>
                </w:p>
            </w:footnote>
        </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
            <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
            <w:endnote w:id="1">
                <w:p>
                    <w:r><w:endnoteRef/></w:r>
                    <w:sdt>
                        <w:sdtPr>
                            <w:alias w:val="EnPick"/>
                            <w:dropDownList><w:listItem w:displayText="End" w:value="end"/></w:dropDownList>
                        </w:sdtPr>
                        <w:sdtContent><w:r><w:t>End</w:t></w:r></w:sdtContent>
                    </w:sdt>
                </w:p>
            </w:endnote>
        </w:endnotes>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p>
                    <w:r><w:t>Body reference</w:t></w:r>
                    <w:r><w:footnoteReference w:id="1"/></w:r>
                    <w:r><w:endnoteReference w:id="1"/></w:r>
                </w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr"/>
                    <w:footerReference w:type="default" r:id="rIdFtr"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdEn" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/footer1.xml".to_owned(), ftr_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&parts).expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open pkg");

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 1);

    let default_lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("default");
    let canvas_opts = PaintOptions {
        show_form_chrome: true,
        form_design_mode: true,
        ..PaintOptions::default()
    };
    let canvas_lists = paint_document_layout(&layout, &pkg, &fonts, &canvas_opts).expect("canvas");

    let count_strokes = |lists: &[rocx_paint_ir::PageDisplayList]| -> usize {
        lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
            .count()
    };
    let count_fills = |lists: &[rocx_paint_ir::PageDisplayList]| -> usize {
        lists[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
            .count()
    };
    assert_eq!(
        count_strokes(&canvas_lists) - count_strokes(&default_lists),
        4,
        "header, footer, footnote, and endnote controls must each emit a design chrome outline"
    );
    assert_eq!(
        count_fills(&canvas_lists) - count_fills(&default_lists),
        3,
        "header, footer, and endnote dropdowns must each emit a dropdown chevron"
    );
}

#[test]
fn word_authored_washout_image_renders_non_white_washed_pixels() {
    let dark_png = solid_png_bytes(4, 4, [20, 60, 140, 255]);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline>
                                <wp:extent cx="914400" cy="914400"/>
                                <wp:docPr id="1" name="WordWashout"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                                        <pic:pic>
                                            <pic:nvPicPr><pic:cNvPr id="1" name="WordWashout"/><pic:cNvPicPr/></pic:nvPicPr>
                                            <pic:blipFill>
                                                <a:blip r:embed="rIdPng"><a:lum bright="70000" contrast="-70000"/></a:blip>
                                                <a:stretch><a:fillRect/></a:stretch>
                                            </pic:blipFill>
                                            <pic:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                            </pic:spPr>
                                        </pic:pic>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let hdr_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#);
    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec();
    let pkg = build_test_pkg(&doc_xml, &hdr_xml, dark_png, svg_bytes);

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let rendered = lists[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawImage { image, .. } => Some(image),
            _ => None,
        })
        .expect("DrawImage command for Word washout");
    let px = &rendered.rgba8[0..4];
    // 0.30 * [20, 60, 140] + 0.70 * 255 = [185, 197, 221]; must NOT clip to solid white [255,255,255].
    assert_ne!(
        px[0..3],
        [255, 255, 255],
        "washout must not render solid white"
    );
    assert!(
        (180..=190).contains(&px[0])
            && (192..=202).contains(&px[1])
            && (216..=226).contains(&px[2]),
        "unexpected washout RGB {px:?}"
    );
    assert_eq!(px[3], 255);
}

#[test]
fn header_table_wpc_canvas_emits_fill_path_commands_with_expected_colors() {
    const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    const WPC_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";

    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wpc="{WPC_NS}" xmlns:wps="{WPS_NS}">
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2552"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r>
                    <mc:AlternateContent>
                        <mc:Choice Requires="wpc">
                            <w:drawing>
                                <wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                                    <wp:simplePos x="0" y="0"/>
                                    <wp:positionH relativeFrom="column"><wp:posOffset>127000</wp:posOffset></wp:positionH>
                                    <wp:positionV relativeFrom="paragraph"><wp:posOffset>25400</wp:posOffset></wp:positionV>
                                    <wp:extent cx="635000" cy="190500"/>
                                    <wp:wrapNone/>
                                    <wp:docPr id="1" name="HeaderLogo"/>
                                    <a:graphic>
                                        <a:graphicData uri="{WPC_NS}">
                                            <wpc:wpc>
                                                <wpc:bg><a:noFill/></wpc:bg>
                                                <wpc:whole><a:ln><a:noFill/></a:ln></wpc:whole>
                                                <wps:wsp>
                                                    <wps:cNvPr id="2" name="WhitePart"/>
                                                    <wps:spPr>
                                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="127000" cy="127000"/></a:xfrm>
                                                        <a:custGeom><a:pathLst><a:path w="10" h="10"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="10" y="0"/></a:lnTo><a:lnTo><a:pt x="10" y="10"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom>
                                                        <a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill>
                                                        <a:ln><a:noFill/></a:ln>
                                                    </wps:spPr>
                                                </wps:wsp>
                                                <wps:wsp>
                                                    <wps:cNvPr id="3" name="BluePart"/>
                                                    <wps:spPr>
                                                        <a:xfrm><a:off x="127000" y="0"/><a:ext cx="254000" cy="127000"/></a:xfrm>
                                                        <a:custGeom><a:pathLst><a:path w="10" h="10"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="10" y="0"/></a:lnTo><a:lnTo><a:pt x="5" y="10"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom>
                                                        <a:solidFill><a:srgbClr val="06376C"/></a:solidFill>
                                                        <a:ln><a:noFill/></a:ln>
                                                    </wps:spPr>
                                                </wps:wsp>
                                            </wpc:wpc>
                                        </a:graphicData>
                                    </a:graphic>
                                </wp:anchor>
                            </w:drawing>
                        </mc:Choice>
                        <mc:Fallback/>
                    </mc:AlternateContent>
                </w:r></w:p></w:tc></w:tr>
            </w:tbl>
        </w:hdr>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_test_pkg(
        &doc_xml,
        &hdr_xml,
        solid_png_bytes(2, 2, [0, 0, 0, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec(),
    );
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let fill_colors: Vec<Rgba8> = lists[0]
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::FillPath { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    assert!(fill_colors.contains(&Rgba8::rgba(0xFF, 0xFF, 0xFF, 0xFF)));
    assert!(fill_colors.contains(&Rgba8::rgba(0x06, 0x37, 0x6C, 0xFF)));
}

#[test]
fn body_alternate_content_wpg_paints_embedded_pic_and_connector_overlay() {
    const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    const WGP_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wpg="{WGP_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <mc:AlternateContent>
                            <mc:Choice Requires="wpg">
                                <w:drawing>
                                    <wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                                        <wp:simplePos x="0" y="0"/>
                                        <wp:positionH relativeFrom="column"><wp:posOffset>127000</wp:posOffset></wp:positionH>
                                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>127000</wp:posOffset></wp:positionV>
                                        <wp:extent cx="1270000" cy="635000"/>
                                        <wp:wrapNone/>
                                        <wp:docPr id="1" name="GroupPic"/>
                                        <a:graphic>
                                            <a:graphicData uri="{WGP_NS}">
                                                <wpg:wgp>
                                                    <wpg:cNvGrpSpPr/>
                                                    <wpg:grpSpPr>
                                                        <a:xfrm>
                                                            <a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/>
                                                            <a:chOff x="0" y="0"/><a:chExt cx="1270000" cy="635000"/>
                                                        </a:xfrm>
                                                    </wpg:grpSpPr>
                                                    <pic:pic>
                                                        <pic:nvPicPr><pic:cNvPr id="2" name="Img"/><pic:cNvPicPr/></pic:nvPicPr>
                                                        <pic:blipFill><a:blip r:embed="rIdPng"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                                                        <pic:spPr>
                                                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm>
                                                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                        </pic:spPr>
                                                    </pic:pic>
                                                    <wps:wsp>
                                                        <wps:cNvPr id="3" name="Arrow"/>
                                                        <wps:spPr>
                                                            <a:xfrm><a:off x="127000" y="127000"/><a:ext cx="381000" cy="254000"/></a:xfrm>
                                                            <a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>
                                                            <a:ln><a:solidFill><a:srgbClr val="4372C4"/></a:solidFill><a:tailEnd type="triangle"/></a:ln>
                                                        </wps:spPr>
                                                    </wps:wsp>
                                                </wpg:wgp>
                                            </a:graphicData>
                                        </a:graphic>
                                    </wp:anchor>
                                </w:drawing>
                            </mc:Choice>
                            <mc:Fallback/>
                        </mc:AlternateContent>
                    </w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let hdr_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p/></w:hdr>"#);
    let pkg = build_test_pkg(
        &doc_xml,
        &hdr_xml,
        solid_png_bytes(4, 4, [10, 120, 200, 255]),
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec(),
    );
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let img_idx = lists[0]
        .commands
        .iter()
        .position(|cmd| matches!(cmd, DisplayCommand::DrawImage { .. }))
        .expect("DrawImage command for wpg pic child");
    let stroke_idx = lists[0]
        .commands
        .iter()
        .position(|cmd| {
            matches!(
                cmd,
                DisplayCommand::StrokePath { color, .. }
                    if *color == Rgba8::rgba(0x43, 0x72, 0xC4, 0xFF)
            )
        })
        .expect("StrokePath command for connector");
    let fill_idx = lists[0]
        .commands
        .iter()
        .position(|cmd| {
            matches!(
                cmd,
                DisplayCommand::FillPath { color, .. }
                    if *color == Rgba8::rgba(0x43, 0x72, 0xC4, 0xFF)
            )
        })
        .expect("FillPath command for triangle arrowhead");
    assert!(img_idx < stroke_idx && stroke_idx < fill_idx);
}

#[test]
fn consecutive_codeblock_paragraphs_emit_single_merged_shading_fill_rect() {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="120" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:customStyle="1" w:styleId="Codeblock">
                <w:name w:val="Codeblock"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr>
                    <w:pBdr>
                        <w:top w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:left w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:bottom w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                        <w:right w:val="single" w:sz="4" w:space="2" w:color="auto"/>
                    </w:pBdr>
                    <w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>
                    <w:spacing w:after="0" w:line="240" w:lineRule="auto"/>
                </w:pPr>
            </w:style>
        </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 2</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Codeblock"/></w:pPr><w:r><w:t>line 3</w:t></w:r></w:p>
                <w:p><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/><w:spacing w:after="120"/></w:pPr><w:r><w:t>spaced 1</w:t></w:r></w:p>
                <w:p><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/></w:pPr><w:r><w:t>spaced 2</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let gray = Rgba8::rgba(0xD9, 0xD9, 0xD9, 0xFF);
    let gray_rects: Vec<_> = lists[0]
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::FillRect { rect, color } if *color == gray => Some(*rect),
            _ => None,
        })
        .collect();
    // 1 merged rect for the 3 contiguous Codeblock lines + 2 separate rects for the 2 spaced paragraphs.
    assert_eq!(gray_rects.len(), 3, "gray_rects={gray_rects:?}");
    assert!(gray_rects[0].height() > gray_rects[1].height() * 2.5);
}

#[test]
fn barcode_field_paints_background_and_foreground_paths() {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p><w:fldSimple w:instr='DISPLAYBARCODE "https://rocx.example" QR \b 0x112233 \f 0xAABBCC \h 1440'/></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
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
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let bg_rgba = Rgba8::rgb(0x11, 0x22, 0x33);
    let fg_rgba = Rgba8::rgb(0xAA, 0xBB, 0xCC);
    let mut bg_idx = None;
    let mut fg_idx = None;
    for (idx, cmd) in lists[0].commands.iter().enumerate() {
        if let DisplayCommand::FillPath { color, .. } = cmd {
            if *color == bg_rgba && bg_idx.is_none() {
                bg_idx = Some(idx);
            } else if *color == fg_rgba && fg_idx.is_none() {
                fg_idx = Some(idx);
            }
        }
    }
    let bg_pos = bg_idx.expect("barcode \\b background FillPath must be painted");
    let fg_pos = fg_idx.expect("barcode \\f foreground FillPath must be painted");
    assert!(
        bg_pos < fg_pos,
        "barcode background ({bg_pos}) must paint before foreground modules ({fg_pos})"
    );
}
