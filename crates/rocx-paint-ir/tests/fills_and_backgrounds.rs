#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    LayoutOptions, RgbColor, layout_document_full,
};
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
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:displayBackgroundShape/></w:settings>"#);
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
    parts.insert("word/_rels/document.xml.rels".to_owned(), doc_rels.into_bytes());
    parts.insert("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(format!("word/media/{media_name}"), media_bytes);

    let borrowed: Vec<(String, &[u8])> = parts.iter().map(|(k, v)| (k.clone(), v.as_slice())).collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open pkg").0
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
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert!(layout.page_background.is_some());

    let painted = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let img_cmd = painted[0].commands.iter().find_map(|c| match c {
        DisplayCommand::FillPathBrush(cmd) => match &cmd.brush {
            PaintBrush::Pattern { image, .. } => Some(image),
            _ => None,
        },
        _ => None,
    }).expect("pattern background must emit FillPathBrush(Pattern)");

    let has_silver = img_cmd.rgba8.as_chunks::<4>().0.iter().any(|px| px[0] == 0xC0 && px[1] == 0xC0 && px[2] == 0xC0);
    let has_yellow = img_cmd.rgba8.as_chunks::<4>().0.iter().any(|px| px[0] == 0xFF && px[1] == 0xFF && px[2] == 0x00);
    assert!(has_silver, "expected silver foreground pixels from fillcolor");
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
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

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
