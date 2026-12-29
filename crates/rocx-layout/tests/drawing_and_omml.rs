//! Task 8 TDD integration tests for `rocx-layout`:
//! DrawingML inline & anchored placement (`Emu -> Points`, `a:srcRect`, `a:xfrm` rotated AABB),
//! text-wrap contours (`wrapSquare`, `wrapTight`, `wrapThrough`, `wrapTopAndBottom`, `wrapNone`),
//! `HeaderFooterAnchorsWrapText` & `LargestWrapTieLeft` compatibility rules,
//! preset geometries + nested `wps:txbx/w:txbxContent` textbox layout,
//! offline security-hardened `usvg` SVG & `image` raster header dimension probing,
//! bounded recursive OMML math layout (`m:oMathPara`, `m:oMath`, `MAX_MATH_DEPTH`),
//! and `LineBox::content_hash` / `shift_line_contents_xy` coverage of spacers.

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, CompatibilityProfile, CompatibilityRule, DocumentLayout, InlineSpacerKind,
    LayoutOptions, MAX_IMAGE_DIMENSION_PX, MAX_MATH_DEPTH, PageLayout, ParagraphBox, RgbColor,
    layout_document_full, probe_raster_dimensions, probe_svg_dimensions,
};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HEADER,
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
const WORD_COMPAT_URI: &str = "http://schemas.microsoft.com/office/word";

struct ExtraPart<'a> {
    part_path: &'a str,
    rel_id: Option<&'a str>,
    rel_type: Option<&'a str>,
    target: Option<&'a str>,
    owner_part_rels: Option<&'a str>,
    content_type: Option<&'a str>,
    bytes: Vec<u8>,
}

fn build_pkg(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    extras: &[ExtraPart<'_>],
) -> OoxmlPackage {
    let mut ct_overrides = String::new();
    let mut doc_rels = format!(
        r#"<Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut other_rels: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    for extra in extras {
        if let Some(ct) = extra.content_type {
            ct_overrides.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{ct}"/>"#,
                extra.part_path
            ));
        }
        if let (Some(rid), Some(rtype), Some(target)) = (extra.rel_id, extra.rel_type, extra.target)
        {
            let rel_xml = format!(r#"<Relationship Id="{rid}" Type="{rtype}" Target="{target}"/>"#);
            if let Some(owner_rels_path) = extra.owner_part_rels {
                other_rels
                    .entry(owner_rels_path.to_owned())
                    .or_default()
                    .push_str(&rel_xml);
            } else {
                doc_rels.push_str(&rel_xml);
            }
        }
        entries.push((extra.part_path.to_owned(), extra.bytes.clone()));
    }

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/>{ct_overrides}<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rels}</Relationships>"#
    );

    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels_xml.into_bytes(),
    ));
    for (rels_path, body) in other_rels {
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{body}</Relationships>"#
        );
        entries.push((rels_path, xml.into_bytes()));
    }
    entries.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    entries.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    entries.push((
        "word/settings.xml".to_owned(),
        settings_xml.as_bytes().to_vec(),
    ));

    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn default_styles() -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
        </w:styles>"#
    )
}

fn settings_with_mode(mode: u32) -> String {
    format!(
        r#"<w:settings xmlns:w="{WML_NS}">
            <w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{WORD_COMPAT_URI}" w:val="{mode}"/>
            </w:compat>
        </w:settings>"#
    )
}

fn layout_pkg(pkg: &OoxmlPackage) -> DocumentLayout {
    let measurer = bundled_measurer();
    layout_document_full(pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
}

fn page_paragraphs(doc: &DocumentLayout, page_idx: usize) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in doc.pages[page_idx].columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn png_header_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::from(*b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13_u32.to_be_bytes());
    let mut ihdr = Vec::from(*b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let ihdr_crc = crc32(&ihdr);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&ihdr_crc.to_be_bytes());

    let idat_payload = [
        0x08_u8, 0xd7, 0x63, 0x60, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01,
    ];
    out.extend_from_slice(&(idat_payload.len() as u32).to_be_bytes());
    let mut idat = Vec::from(*b"IDAT");
    idat.extend_from_slice(&idat_payload);
    let idat_crc = crc32(&idat);
    out.extend_from_slice(&idat);
    out.extend_from_slice(&idat_crc.to_be_bytes());

    out.extend_from_slice(&0_u32.to_be_bytes());
    let iend = *b"IEND";
    let iend_crc = crc32(&iend);
    out.extend_from_slice(&iend);
    out.extend_from_slice(&iend_crc.to_be_bytes());
    out
}

fn jpeg_header_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    // DQT (quantization table 0, 64 entries)
    out.extend_from_slice(&[0xff, 0xdb, 0x00, 0x43, 0x00]);
    out.extend_from_slice(&[1_u8; 64]);
    // SOF0
    out.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
    // SOS
    out.extend_from_slice(&[0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00]);
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

fn gif_header_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::from(*b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    // Packed=0x80 (GCT flag=1, 2 colors -> 6 bytes), bg=0, aspect=0
    out.extend_from_slice(&[0x80, 0x00, 0x00]);
    out.extend_from_slice(&[0_u8; 6]);
    // Image Descriptor (0x2c) + left(2)=0 + top(2)=0 + width(2) + height(2) + packed=0
    out.push(0x2c);
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0x00);
    // LZW minimum code size + terminator + GIF trailer
    out.extend_from_slice(&[0x02, 0x00, 0x3b]);
    out
}

fn bmp_header_bytes(width: i32, height: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(54);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.resize(54, 0);
    out
}

fn webp_vp8_header_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&22_u32.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8 ");
    out.extend_from_slice(&10_u32.to_le_bytes());
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x9d, 0x01, 0x2a]);
    out.extend_from_slice(&(width & 0x3fff).to_le_bytes());
    out.extend_from_slice(&(height & 0x3fff).to_le_bytes());
    out
}

fn pic_graphic_xml(rel_id: &str, cx: i64, cy: i64, rot_60k: i64, crop_attr: &str) -> String {
    format!(
        r#"<a:graphic xmlns:a="{A_NS}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:srcRect {crop_attr}/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm rot="{rot_60k}" flipH="1"><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>"#
    )
}

#[test]
fn inline_and_anchored_drawing_resolve_emu_crop_rotation_and_wrap() {
    let png_40x20 = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/img1.png",
        rel_id: Some("rIdImg1"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/img1.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png_40x20,
    }];

    // 1. Inline rotated 90deg (5400000 in 60k deg) 72pt x 36pt -> rotated AABB is 36pt x 72pt.
    //    Second inline omits cy (cy="0") and crops 25% left + 25% right -> 20x20 cropped aspect -> 72x72pt.
    let g_inline_rot = pic_graphic_xml("rIdImg1", 914_400, 457_200, 5_400_000, "");
    let g_inline_crop = pic_graphic_xml(
        "rIdImg1",
        914_400,
        0,
        0,
        r#"l="25000" r="25000" t="0" b="0""#,
    );
    let doc_inline = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p>
                    <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="Rot"/>{g_inline_rot}</wp:inline></w:drawing></w:r>
                    <w:r><w:t xml:space="preserve"> Mid </w:t></w:r>
                    <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="0"/><wp:docPr id="2" name="Crop"/>{g_inline_crop}</wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg_inline = build_pkg(
        &doc_inline,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let layout_inline = layout_pkg(&pkg_inline);
    let p0 = page_paragraphs(&layout_inline, 0)[0];
    let drawings: Vec<_> = p0.lines[0]
        .spacers
        .iter()
        .filter_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some((s, db)),
            _ => None,
        })
        .collect();
    assert_eq!(
        drawings.len(),
        2,
        "both inline drawings must produce populated DrawingBox"
    );
    let (sp_rot, db_rot) = drawings[0];
    assert_eq!(db_rot.embed_rel_id.as_deref(), Some("rIdImg1"));
    assert!((db_rot.rotation_deg - 90.0).abs() < 0.01);
    assert!(db_rot.flip_h);
    assert!(
        (sp_rot.width_pt - 36.0).abs() < 0.5 && (sp_rot.height_pt - 72.0).abs() < 0.5,
        "90-deg rotated 72x36 drawing must reserve 36x72 rotated AABB, got {}x{}",
        sp_rot.width_pt,
        sp_rot.height_pt
    );
    assert!(
        (db_rot.rect.width() - 72.0).abs() < 0.5 && (db_rot.rect.height() - 36.0).abs() < 0.5,
        "unrotated DrawingBox rect should stay 72x36 centered in AABB"
    );

    let (sp_crop, db_crop) = drawings[1];
    assert!(
        (sp_crop.width_pt - 72.0).abs() < 0.5 && (sp_crop.height_pt - 72.0).abs() < 0.5,
        "cropped 40x20 image with l=25%, r=25% must scale to 1:1 (72x72), got {}x{}",
        sp_crop.width_pt,
        sp_crop.height_pt
    );
    assert!((db_crop.rect.height() - 72.0).abs() < 0.5);

    // 2. Wrap modes: wrapSquare, wrapTight (triangle polygon), wrapThrough (U-polygon), wrapTopAndBottom, wrapNone.
    let long_prose = "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega ".repeat(8);

    // 2a. wrapSquare on left edge (x=72, y=72, w=100, h=60, distR=10pt -> excludes up to x=182 for y in [72, 132]).
    let doc_square = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="127000">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="762000"/>
                        <wp:wrapSquare wrapText="bothSides"/>
                        <wp:docPr id="10" name="Sq"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>{long_prose}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 1_270_000, 762_000, 0, "")
    );
    let sq_layout = layout_pkg(&build_pkg(
        &doc_square,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let sq_para = page_paragraphs(&sq_layout, 0)[0];
    assert!(
        sq_para.lines[0].rect.x0 >= 181.5,
        "wrapSquare first line must clear anchor right+distR (182pt), got x0={}",
        sq_para.lines[0].rect.x0
    );
    assert!(
        sq_para
            .lines
            .iter()
            .any(|l| l.rect.y0 >= 131.5 && (l.rect.x0 - 72.0).abs() < 1.0),
        "lines below wrapSquare anchor must return to left margin 72pt"
    );

    // 2b. wrapTight with right-pointing triangle polygon: widest at middle y, narrower near top.
    let doc_tight = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="2540000" cy="1143000"/>
                        <wp:wrapTight wrapText="bothSides">
                            <wp:wrapPolygon edited="0">
                                <wp:start x="0" y="0"/>
                                <wp:lineTo x="21600" y="10800"/>
                                <wp:lineTo x="0" y="21600"/>
                                <wp:lineTo x="0" y="0"/>
                            </wp:wrapPolygon>
                        </wp:wrapTight>
                        <wp:docPr id="11" name="Tight"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>{long_prose}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 2_540_000, 1_143_000, 0, "")
    );
    let tight_layout = layout_pkg(&build_pkg(
        &doc_tight,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert!(
        tight_layout.pages[0].floating_anchors[0]
            .wrap_polygon_pt
            .len()
            >= 3
    );
    let tight_para = page_paragraphs(&tight_layout, 0)[0];
    let top_x0 = tight_para.lines[0].rect.x0;
    let mid_x0 = tight_para
        .lines
        .iter()
        .map(|l| l.rect.x0)
        .fold(0.0_f64, f64::max);
    assert!(
        mid_x0 > top_x0 + 30.0,
        "wrapTight triangular contour must push middle line further right ({mid_x0}) than top line ({top_x0})"
    );

    // 2c. wrapThrough with U-shape polygon (gap across x in 20%..80% at top) allows text inside pocket.
    let u_words = "One Two Three Four Five Six Seven Eight Nine Ten ".repeat(6);
    let doc_through = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="5080000" cy="762000"/>
                        <wp:wrapThrough wrapText="bothSides">
                            <wp:wrapPolygon edited="0">
                                <wp:start x="0" y="0"/>
                                <wp:lineTo x="4000" y="0"/>
                                <wp:lineTo x="4000" y="18000"/>
                                <wp:lineTo x="17600" y="18000"/>
                                <wp:lineTo x="17600" y="0"/>
                                <wp:lineTo x="21600" y="0"/>
                                <wp:lineTo x="21600" y="21600"/>
                                <wp:lineTo x="0" y="21600"/>
                                <wp:lineTo x="0" y="0"/>
                            </wp:wrapPolygon>
                        </wp:wrapThrough>
                        <wp:docPr id="12" name="Through"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>{u_words}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 5_080_000, 762_000, 0, "")
    );
    let thr_layout = layout_pkg(&build_pkg(
        &doc_through,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let thr_para = page_paragraphs(&thr_layout, 0)[0];
    // Anchor spans x=72..472 (width=400pt). U-shape opening is x ~ 72+74=146 .. 72+326=398.
    assert!(
        thr_para
            .lines
            .iter()
            .any(|l| l.rect.y0 < 120.0 && l.rect.x0 >= 140.0 && l.rect.x1 <= 405.0),
        "wrapThrough U-shape must permit text line segment inside the central hollow gap"
    );

    // 2d. wrapTopAndBottom excludes whole band [72, 132+10=142].
    let doc_tb = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="127000" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="762000"/>
                        <wp:wrapTopAndBottom/>
                        <wp:docPr id="13" name="TopBot"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Below Anchor</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 1_270_000, 762_000, 0, "")
    );
    let tb_layout = layout_pkg(&build_pkg(
        &doc_tb,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let tb_para = page_paragraphs(&tb_layout, 0)[0];
    assert!(
        tb_para.lines[0].rect.y0 >= 141.5,
        "wrapTopAndBottom must push lines below y=142pt, got y0={}",
        tb_para.lines[0].rect.y0
    );

    // 2e. wrapNone + behindDoc="1" does not exclude text at all.
    let doc_none = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="1" allowOverlap="1">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="762000"/>
                        <wp:wrapNone/>
                        <wp:docPr id="14" name="Behind"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Over Image</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 1_270_000, 762_000, 0, "")
    );
    let none_layout = layout_pkg(&build_pkg(
        &doc_none,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert!(none_layout.pages[0].floating_anchors[0].behind_doc);
    let none_para = page_paragraphs(&none_layout, 0)[0];
    assert!((none_para.lines[0].rect.x0 - 72.0).abs() < 0.5);
    assert!((none_para.lines[0].rect.y0 - 72.0).abs() < 0.5);

    // 2f. LargestWrapTieLeft: centered 68pt anchor on 468pt col leaves 200pt left & 200pt right tie.
    let doc_tie = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:align>center</wp:align></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="863600" cy="762000"/>
                        <wp:wrapSquare wrapText="largest"/>
                        <wp:docPr id="15" name="Tie"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Tie side word</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdImg1", 863_600, 762_000, 0, "")
    );
    let pkg_tie_12 = build_pkg(
        &doc_tie,
        &default_styles(),
        &settings_with_mode(12),
        &extras,
    );
    let pkg_tie_15 = build_pkg(
        &doc_tie,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let check_tie = |pkg: &OoxmlPackage| {
        let prof = CompatibilityProfile::from_package(pkg);
        let l = layout_pkg(pkg);
        let x0 = page_paragraphs(&l, 0)[0].lines[0].rect.x0;
        if prof.applies(CompatibilityRule::LargestWrapTieLeft) {
            assert!(
                x0 < 80.0,
                "tie-left compat rule must put line on left (x0={x0})"
            );
        } else {
            assert!(
                x0 > 270.0,
                "tie-right compat rule must put line on right (x0={x0})"
            );
        }
    };
    check_tie(&pkg_tie_12);
    check_tie(&pkg_tie_15);
}

#[test]
fn header_footer_anchors_respect_compat_wrap_rule() {
    let png = png_header_bytes(40, 20);
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:p><w:r><w:drawing>
                <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                    <wp:positionH relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionH>
                    <wp:positionV relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionV>
                    <wp:extent cx="2540000" cy="1270000"/>
                    <wp:wrapSquare wrapText="bothSides"/>
                    <wp:docPr id="20" name="HdrFloat"/>
                    {}
                </wp:anchor>
            </w:drawing></w:r></w:p>
        </w:hdr>"#,
        pic_graphic_xml("rIdHdrImg", 2_540_000, 1_270_000, 0, "")
    );
    let extras = [
        ExtraPart {
            part_path: "word/header1.xml",
            rel_id: Some("rIdH1"),
            rel_type: Some(REL_TYPE_HEADER),
            target: Some("header1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_HEADER),
            bytes: hdr_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/media/hdr_img.png",
            rel_id: Some("rIdHdrImg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/hdr_img.png"),
            owner_part_rels: Some("word/_rels/header1.xml.rels"),
            content_type: None,
            bytes: png,
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p><w:r><w:t>Body text overlapping header anchor band</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdH1"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );

    let mut observed_wrap = false;
    let mut observed_nowrap = false;
    for mode in [12_u32, 15_u32] {
        let pkg = build_pkg(
            &doc_xml,
            &default_styles(),
            &settings_with_mode(mode),
            &extras,
        );
        let prof = CompatibilityProfile::from_package(&pkg);
        let should_wrap = prof.applies(CompatibilityRule::HeaderFooterAnchorsWrapText);
        let layout = layout_pkg(&pkg);
        assert!(
            !layout.pages[0].floating_anchors.is_empty(),
            "header anchor must still be emitted in floating_anchors in mode {mode}"
        );
        let body_p = page_paragraphs(&layout, 0)[0];
        let x0 = body_p.lines[0].rect.x0;
        if should_wrap {
            observed_wrap = true;
            assert!(
                x0 >= 271.5,
                "mode {mode} applies HeaderFooterAnchorsWrapText: body line must wrap past 72+200=272pt, got x0={x0}"
            );
        } else {
            observed_nowrap = true;
            assert!(
                (x0 - 72.0).abs() < 0.5,
                "mode {mode} omits HeaderFooterAnchorsWrapText: body line stays at 72pt, got x0={x0}"
            );
        }
    }
    assert!(observed_wrap && observed_nowrap);
}

#[test]
fn drawingml_preset_geometry_and_textbox_layout() {
    let presets = [
        "rect",
        "roundRect",
        "ellipse",
        "triangle",
        "rightArrow",
        "leftArrow",
        "upArrow",
        "downArrow",
        "line",
    ];
    let mut shape_paras = String::new();
    for (idx, prst) in presets.iter().enumerate() {
        let txbx_xml = if idx == 0 {
            r#"<wps:txbx><w:txbxContent><w:p><w:r><w:t>Inside Shape Textbox</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/>"#
        } else {
            r#"<wps:bodyPr/>"#
        };
        shape_paras.push_str(&format!(
            r#"<w:p><w:r><w:drawing><wp:inline>
                <wp:extent cx="1828800" cy="914400"/>
                <wp:docPr id="{}" name="{prst}"/>
                <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                    <wps:wsp>
                        <wps:cNvSpPr/>
                        <wps:spPr>
                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                            <a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom>
                            <a:solidFill><a:srgbClr val="336699"/></a:solidFill>
                            <a:ln w="25400"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln>
                        </wps:spPr>
                        {txbx_xml}
                    </wps:wsp>
                </a:graphicData></a:graphic>
            </wp:inline></w:drawing></w:r></w:p>"#,
            idx + 100
        ));
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>{shape_paras}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &settings_with_mode(15), &[]);
    let layout = layout_pkg(&pkg);
    let mut found_boxes = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    for line in p.lines.iter() {
                        for sp in line.spacers.iter() {
                            if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                                found_boxes.push(db.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(found_boxes.len(), presets.len());
    for (idx, db) in found_boxes.iter().enumerate() {
        let path = db
            .vector_path
            .as_ref()
            .unwrap_or_else(|| panic!("preset {} missing vector_path", presets[idx]));
        assert!(!path.elements().is_empty());
        assert_eq!(db.fill_color, Some(RgbColor::new(0x33, 0x66, 0x99)));
        assert_eq!(db.stroke_color, Some(RgbColor::new(0x11, 0x22, 0x33)));
        assert!((db.stroke_width_pt - 2.0).abs() < 0.05);
    }

    // First shape carries nested textbox content constrained to shape bounds minus bodyPr insets.
    let shape0 = &found_boxes[0];
    assert_eq!(shape0.textbox_blocks.len(), 1);
    let BlockBox::Paragraph(tb_para) = &shape0.textbox_blocks[0] else {
        panic!("expected Paragraph inside textbox_blocks");
    };
    assert!(!tb_para.lines.is_empty());
    assert!(!tb_para.lines[0].runs.is_empty());
    assert!(
        tb_para.rect.x0 >= shape0.rect.x0 + 7.1 && tb_para.rect.y0 >= shape0.rect.y0 + 3.5,
        "textbox paragraph {:?} must start inside shape {:?} + (7.2, 3.6) insets",
        tb_para.rect,
        shape0.rect
    );
    assert!(tb_para.rect.x1 <= shape0.rect.x1 - 7.1);
}

#[test]
fn svg_header_probe_rejects_external_fetch_and_scales_cleanly() {
    let hostile_svg_http = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><image href="https://evil.example/track.png" width="200" height="100"/><rect width="200" height="100" fill="red"/></svg>"#;
    let probed_http = probe_svg_dimensions(hostile_svg_http).expect("safe outer SVG dims");
    assert!(probed_http.rejected_external_refs >= 1);
    assert_eq!(
        probed_http.rendered_image_nodes, 0,
        "external image URI must never produce a rendered usvg Image node"
    );
    assert!((probed_http.width_pt - 150.0).abs() < 0.5);
    assert!((probed_http.height_pt - 75.0).abs() < 0.5);

    let hostile_svg_use = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><use href="file:///etc/passwd"/></svg>"#;
    let probed_use = probe_svg_dimensions(hostile_svg_use).expect("safe outer SVG dims");
    assert!(probed_use.rejected_external_refs >= 1);

    let hostile_svg_dtd =
        br#"<!DOCTYPE svg [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><svg width="100" height="100"/>"#;
    assert!(
        probe_svg_dimensions(hostile_svg_dtd).is_none(),
        "DTD / ENTITY SVG must be refused"
    );

    // Raster dimension probes (all 5 enabled codecs + oversized header rejection).
    assert_eq!(
        probe_raster_dimensions(&png_header_bytes(640, 480)),
        Some((640, 480))
    );
    assert_eq!(
        probe_raster_dimensions(&jpeg_header_bytes(320, 240)),
        Some((320, 240))
    );
    assert_eq!(
        probe_raster_dimensions(&gif_header_bytes(120, 90)),
        Some((120, 90))
    );
    assert_eq!(
        probe_raster_dimensions(&bmp_header_bytes(80, 40)),
        Some((80, 40))
    );
    assert_eq!(
        probe_raster_dimensions(&webp_vp8_header_bytes(400, 200)),
        Some((400, 200))
    );
    assert!(
        probe_raster_dimensions(&png_header_bytes(MAX_IMAGE_DIMENSION_PX + 1, 16)).is_none(),
        "oversized PNG dimension header must be rejected"
    );
    // Minimal JXL codestream header encoding 64x32 (div8=0, size=(w,h)) and container signature check.
    assert!(rocx_layout::is_jxl_signature(&[0xFF, 0x0A, 0x00]));
    assert!(rocx_layout::is_jxl_signature(&[
        0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ]));
    assert!(
        probe_raster_dimensions(&[0xFF, 0x0A]).is_none(),
        "truncated JXL codestream must return None without panicking"
    );
    assert!(
        probe_raster_dimensions(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
        .is_none(),
        "truncated JXL container must return None without panicking"
    );

    // End-to-end DOCX with asvg:svgBlip + partial wp:extent (cx=144pt, cy=0) scales cleanly 2:1 -> 72pt height.
    let svg_200x100 =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100"/></svg>"#;
    let fallback_png = png_header_bytes(40, 40);
    let extras = [
        ExtraPart {
            part_path: "word/media/fallback.png",
            rel_id: Some("rIdPng"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/fallback.png"),
            owner_part_rels: None,
            content_type: None,
            bytes: fallback_png,
        },
        ExtraPart {
            part_path: "word/media/vector.svg",
            rel_id: Some("rIdSvg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/vector.svg"),
            owner_part_rels: None,
            content_type: None,
            bytes: svg_200x100.to_vec(),
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}">
            <w:body><w:p><w:r><w:drawing><wp:inline>
                <wp:extent cx="1828800" cy="0"/>
                <wp:docPr id="1" name="SvgPic"/>
                <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                    <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="SvgPic"/><pic:cNvPicPr/></pic:nvPicPr>
                    <pic:blipFill>
                        <a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext></a:extLst></a:blip>
                        <a:stretch><a:fillRect/></a:stretch>
                    </pic:blipFill>
                    <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="0"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                </a:graphicData></a:graphic>
            </wp:inline></w:drawing></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let layout = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let p0 = page_paragraphs(&layout, 0)[0];
    let InlineSpacerKind::InlineDrawing(Some(db)) = &p0.lines[0].spacers[0].kind else {
        panic!("expected InlineDrawing spacer");
    };
    assert!(
        (db.rect.width() - 144.0).abs() < 0.5 && (db.rect.height() - 72.0).abs() < 0.5,
        "SVG 200x100 scaled to cx=144pt must produce height=72pt, got {}x{}",
        db.rect.width(),
        db.rect.height()
    );
}

#[test]
fn omml_builds_aligned_fraction_radical_sup_sub_nary_and_matrix_boxes() {
    // 1. Display quadratic equation + inline equation + 2x2 matrix + nary + subSup + acc + bar + eqArr.
    let quadratic_omml = r#"<m:oMathPara><m:oMathParaPr><m:jc m:val="center"/></m:oMathParaPr><m:oMath>
            <m:r><m:t>x=</m:t></m:r>
            <m:f>
                <m:num>
                    <m:r><m:t>-b±</m:t></m:r>
                    <m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:e>
                        <m:sSup><m:e><m:r><m:t>b</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>
                        <m:r><m:t>-4ac</m:t></m:r>
                    </m:e></m:rad>
                </m:num>
                <m:den><m:r><m:t>2a</m:t></m:r></m:den>
            </m:f>
        </m:oMath></m:oMathPara>"#;
    let matrix_and_nary_omml = r#"<m:oMathPara><m:oMath>
            <m:nary>
                <m:naryPr><m:chr m:val="∑"/><m:limLoc m:val="undOvr"/></m:naryPr>
                <m:sub><m:r><m:t>i=1</m:t></m:r></m:sub>
                <m:sup><m:r><m:t>n</m:t></m:r></m:sup>
                <m:e>
                    <m:sSubSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sub><m:r><m:t>i</m:t></m:r></m:sub><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSubSup>
                </m:e>
            </m:nary>
            <m:d><m:dPr><m:begChr m:val="("/><m:endChr m:val=")"/></m:dPr><m:e><m:m>
                <m:mr><m:e><m:r><m:t>1</m:t></m:r></m:e><m:e><m:r><m:t>0</m:t></m:r></m:e></m:mr>
                <m:mr><m:e><m:r><m:t>0</m:t></m:r></m:e><m:e><m:r><m:t>1</m:t></m:r></m:e></m:mr>
            </m:m></m:e></m:d>
            <m:acc><m:accPr><m:chr m:val="^"/></m:accPr><m:e><m:r><m:t>y</m:t></m:r></m:e></m:acc>
            <m:bar><m:barPr><m:pos m:val="top"/></m:barPr><m:e><m:r><m:t>z</m:t></m:r></m:e></m:bar>
        </m:oMath></m:oMathPara>"#;
    let inline_omml = r#"<m:oMath><m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f></m:oMath>"#;
    let eq_arr_omml = r#"<m:oMathPara><m:oMath><m:eqArr><m:e><m:r><m:t>x=1</m:t></m:r></m:e><m:e><m:r><m:t>y=2</m:t></m:r></m:e></m:eqArr></m:oMath></m:oMathPara>"#;

    // 2. Excessively nested equation exceeding MAX_MATH_DEPTH must truncate cleanly without panic.
    let mut deep_omml = String::from("<m:r><m:t>leaf</m:t></m:r>");
    for _ in 0..(MAX_MATH_DEPTH + 16) {
        deep_omml =
            format!("<m:f><m:num>{deep_omml}</m:num><m:den><m:r><m:t>1</m:t></m:r></m:den></m:f>");
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
            <w:body>
                <w:p>{quadratic_omml}</w:p>
                <w:p>{matrix_and_nary_omml}</w:p>
                <w:p><w:r><w:t xml:space="preserve">Before </w:t></w:r>{inline_omml}<w:r><w:t xml:space="preserve"> After</w:t></w:r></w:p>
                <w:p>{eq_arr_omml}</w:p>
                <w:p><m:oMath>{deep_omml}</m:oMath></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );

    let layout = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &[],
    ));
    let mut paras = Vec::new();
    for page_idx in 0..layout.pages.len() {
        paras.extend(page_paragraphs(&layout, page_idx));
    }
    assert_eq!(paras.len(), 5);

    // Display quadratic equation: centered on line & carries runs, rules, paths.
    let q_sp = &paras[0].lines[0].spacers[0];
    let InlineSpacerKind::Equation(Some(q_math)) = &q_sp.kind else {
        panic!("expected populated Equation spacer for quadratic formula");
    };
    assert!(!q_math.runs.is_empty());
    assert!(
        q_math.rules.len() >= 2,
        "quadratic formula needs fraction bar + radical overbar, got {}",
        q_math.rules.len()
    );
    assert!(!q_math.paths.is_empty(), "radical must emit BezPath");
    assert!(
        q_sp.x_pt > 120.0,
        "center-aligned oMathPara must center on line"
    );
    assert!((q_math.baseline_y_pt - paras[0].lines[0].baseline_y_pt).abs() < 0.5);

    // 2x2 Matrix + nary + acc + bar.
    let InlineSpacerKind::Equation(Some(m_math)) = &paras[1].lines[0].spacers[0].kind else {
        panic!("expected Equation spacer for matrix+nary");
    };
    assert!(m_math.runs.len() >= 9);
    assert!(!m_math.rules.is_empty(), "m:bar should emit rule");
    assert!(
        m_math.paths.len() >= 2,
        "2x2 delimiter should emit stretched paths"
    );

    // Inline math baseline aligned with surrounding "Before " / " After" text.
    let p_inline = paras[2];
    assert_eq!(p_inline.lines[0].runs.len(), 2);
    let before_run = &p_inline.lines[0].runs[0];
    let after_run = &p_inline.lines[0].runs[1];
    let sp_in = &p_inline.lines[0].spacers[0];
    let InlineSpacerKind::Equation(Some(in_math)) = &sp_in.kind else {
        panic!("expected inline Equation");
    };
    assert!((in_math.baseline_y_pt - p_inline.lines[0].baseline_y_pt).abs() < 0.5);
    assert!((in_math.baseline_y_pt - before_run.baseline_y_pt).abs() < 0.5);
    assert!(after_run.x_pt >= sp_in.x_pt + sp_in.width_pt - 0.1);

    // EqArr builds cleanly.
    let InlineSpacerKind::Equation(Some(arr_math)) = &paras[3].lines[0].spacers[0].kind else {
        panic!("expected eqArr Equation");
    };
    assert!(arr_math.runs.len() >= 2 && arr_math.rect.height() > 16.0);

    // Deeply nested equation bounded by MAX_MATH_DEPTH without panic.
    let InlineSpacerKind::Equation(Some(deep_math)) = &paras[4].lines[0].spacers[0].kind else {
        panic!("expected bounded Equation spacer");
    };
    assert!(deep_math.rect.width() > 0.0 && deep_math.rect.height() > 0.0);
}

#[test]
fn layout_hash_and_shift_track_inline_drawing_math_and_anchors() {
    let png = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/hash.png",
        rel_id: Some("rIdH"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/hash.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png,
    }];
    // Place inline drawing + inline math inside a vertically centered table cell so shift_blocks_xy moves them.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:m="{OMML_NS}">
            <w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="2880" w:hRule="exact"/></w:trPr>
                        <w:tc><w:tcPr><w:vAlign w:val="center"/></w:tcPr>
                            <w:p>
                                <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="228600"/><wp:docPr id="1" name="CellImg"/>{}</wp:inline></w:drawing></w:r>
                                <m:oMath><m:f><m:num><m:r><m:t>p</m:t></m:r></m:num><m:den><m:r><m:t>q</m:t></m:r></m:den></m:f></m:oMath>
                            </w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdH", 457_200, 228_600, 0, "")
    );
    let base = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let BlockBox::Table(tbl) = &base.pages[0].columns[0].blocks[0] else {
        panic!("expected Table");
    };
    let BlockBox::Paragraph(cell_p) = &tbl.rows[0].cells[0].blocks[0] else {
        panic!("expected cell Paragraph");
    };
    let line = &cell_p.lines[0];
    assert!(
        line.rect.y0 > 100.0,
        "vAlign=center inside 144pt row must vertically shift cell line downward"
    );
    let InlineSpacerKind::InlineDrawing(Some(cell_db)) = &line.spacers[0].kind else {
        panic!("expected InlineDrawing in cell");
    };
    assert!(
        (cell_db.rect.y0 - line.spacers[0].y_pt).abs() < 0.5 && cell_db.rect.y0 > 100.0,
        "DrawingBox.rect inside spacer must shift along with centered table cell"
    );
    let InlineSpacerKind::Equation(Some(cell_math)) = &line.spacers[1].kind else {
        panic!("expected Equation in cell");
    };
    assert!(
        cell_math.rect.y0 > 100.0 && (cell_math.baseline_y_pt - line.baseline_y_pt).abs() < 0.5,
        "MathLayoutBox inside spacer must shift along with centered table cell"
    );

    // Mutating inline DrawingBox / MathLayoutBox / spacer kind must alter PageLayout::content_hash.
    let base_hash = base.pages[0].content_hash();
    let mut mutated_page: PageLayout = (*base.pages[0]).clone();
    {
        let cols = Arc::make_mut(&mut mutated_page.columns);
        let col_blocks = Arc::make_mut(&mut cols[0].blocks);
        let BlockBox::Table(mut_tbl) = &mut col_blocks[0] else {
            unreachable!();
        };
        let rows = Arc::make_mut(&mut Arc::make_mut(mut_tbl).rows);
        let cells = Arc::make_mut(&mut rows[0].cells);
        let blocks = Arc::make_mut(&mut cells[0].blocks);
        let BlockBox::Paragraph(mut_p) = &mut blocks[0] else {
            unreachable!();
        };
        let lines = Arc::make_mut(&mut Arc::make_mut(mut_p).lines);
        let spacers = Arc::make_mut(&mut lines[0].spacers);
        if let InlineSpacerKind::InlineDrawing(Some(db)) = &mut spacers[0].kind {
            Arc::make_mut(db).fill_color = Some(RgbColor::new(0xaa, 0xbb, 0xcc));
        }
    }
    assert_ne!(
        base_hash,
        mutated_page.content_hash(),
        "mutating InlineDrawing payload must change PageLayout::content_hash"
    );

    let mut mutated_math: PageLayout = (*base.pages[0]).clone();
    {
        let cols = Arc::make_mut(&mut mutated_math.columns);
        let col_blocks = Arc::make_mut(&mut cols[0].blocks);
        let BlockBox::Table(mut_tbl) = &mut col_blocks[0] else {
            unreachable!();
        };
        let rows = Arc::make_mut(&mut Arc::make_mut(mut_tbl).rows);
        let cells = Arc::make_mut(&mut rows[0].cells);
        let blocks = Arc::make_mut(&mut cells[0].blocks);
        let BlockBox::Paragraph(mut_p) = &mut blocks[0] else {
            unreachable!();
        };
        let lines = Arc::make_mut(&mut Arc::make_mut(mut_p).lines);
        let spacers = Arc::make_mut(&mut lines[0].spacers);
        if let InlineSpacerKind::Equation(Some(mb)) = &mut spacers[1].kind {
            Arc::make_mut(mb).baseline_y_pt += 3.0;
        }
    }
    assert_ne!(
        base_hash,
        mutated_math.content_hash(),
        "mutating Equation payload must change PageLayout::content_hash"
    );
}

#[test]
fn keep_lines_and_keep_next_relocate_floating_anchor_to_next_page() {
    let png = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/reloc.png",
        rel_id: Some("rIdReloc"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/reloc.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png,
    }];
    // Page height 288pt, top/bottom margins 72pt -> 144pt usable body height.
    // Fill top ~115pt, then put a 4-line keepLines paragraph owning a floating anchor near bottom.
    let mut filler = String::new();
    for i in 1..=9 {
        filler.push_str(&format!(
            r#"<w:p><w:r><w:t>Filler line {i} pushing close to page bottom.</w:t></w:r></w:p>"#
        ));
    }
    let long_keep_text = "Anchored keepLines paragraph spanning at least four lines across narrow page height so it cannot fit below filler lines. ".repeat(3);
    let doc_keep_lines = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                {filler}
                <w:p>
                    <w:pPr><w:keepLines/></w:pPr>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="914400" cy="457200"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="51" name="KeepLinesAnchor"/>
                            {}
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t>{long_keep_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="5760"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdReloc", 914_400, 457_200, 0, "")
    );
    let layout_kl = layout_pkg(&build_pkg(
        &doc_keep_lines,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert_eq!(layout_kl.pages.len(), 2);
    assert!(
        layout_kl.pages[0].floating_anchors.is_empty(),
        "keepLines paragraph moving to page 1 must not strand its anchor on page 0"
    );
    assert_eq!(
        layout_kl.pages[1].floating_anchors.len(),
        1,
        "keepLines paragraph anchor must relocate onto page 1"
    );

    // Also verify keepNext moves a 1-line anchored paragraph + its anchor when next para overflows.
    let mut filler_kn = String::new();
    for i in 1..=8 {
        filler_kn.push_str(&format!(
            r#"<w:p><w:r><w:t>KeepNext filler {i}.</w:t></w:r></w:p>"#
        ));
    }
    let doc_keep_next = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                {filler_kn}
                <w:p>
                    <w:pPr><w:keepNext/></w:pPr>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="914400" cy="457200"/>
                            <wp:wrapNone/>
                            <wp:docPr id="52" name="KeepNextAnchor"/>
                            {}
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t>Heading with anchor</w:t></w:r>
                </w:p>
                <w:p><w:pPr><w:keepLines/></w:pPr><w:r><w:t>{long_keep_text}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="5760"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdReloc", 914_400, 457_200, 0, "")
    );
    let layout_kn = layout_pkg(&build_pkg(
        &doc_keep_next,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert!(layout_kn.pages.len() >= 2);
    assert!(
        layout_kn.pages[0].floating_anchors.is_empty(),
        "keepNext paragraph moving to page 1 must not strand its anchor on page 0"
    );
    assert_eq!(layout_kn.pages[1].floating_anchors.len(), 1);
}

#[test]
fn empty_and_anchor_only_paragraphs_clear_wrap_top_and_bottom_obstacles() {
    let png = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/tb.png",
        rel_id: Some("rIdTb"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/tb.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png,
    }];
    // Para 0 emits wrapTopAndBottom obstacle covering y = 72..142.
    // Para 1 is an empty spacer <w:p/>, Para 2 is an anchor-only paragraph <w:p><w:r><w:drawing><wp:anchor.../></w:drawing></w:r></w:p>,
    // Para 3 is following body text. Neither Para 1 nor Para 2 may overlap y = 72..142.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="127000" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="762000"/>
                        <wp:wrapTopAndBottom/>
                        <wp:docPr id="61" name="TopBotWall"/>
                        {pic1}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Lead text below wall</w:t></w:r></w:p>
                <w:p/>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="1" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>2540000</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="457200" cy="457200"/>
                        <wp:wrapNone/>
                        <wp:docPr id="62" name="AnchorOnlyHolder"/>
                        {pic2}
                    </wp:anchor>
                </w:drawing></w:r></w:p>
                <w:p><w:r><w:t>Final paragraph</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic1 = pic_graphic_xml("rIdTb", 1_270_000, 762_000, 0, ""),
        pic2 = pic_graphic_xml("rIdTb", 457_200, 457_200, 0, ""),
    );
    let layout = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let paras = page_paragraphs(&layout, 0);
    assert_eq!(paras.len(), 4);
    assert!(
        paras[0].content_rect.y0 >= 141.5,
        "lead paragraph must clear [72, 142], got y0={}",
        paras[0].content_rect.y0
    );
    assert!(
        paras[1].content_rect.y0 >= 141.5
            && paras[1].content_rect.y0 >= paras[0].content_rect.y1 - 0.1,
        "empty spacer paragraph must stay below obstacle & para 0, got {:?}",
        paras[1].content_rect
    );
    assert!(
        paras[2].content_rect.y0 >= paras[1].content_rect.y1 - 0.1,
        "anchor-only paragraph must stay below empty spacer & obstacle, got {:?}",
        paras[2].content_rect
    );

    // Also test empty spacer paragraph directly after an anchor-only wrapTopAndBottom holder.
    let doc_direct_empty = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="762000"/>
                        <wp:wrapTopAndBottom/>
                        <wp:docPr id="63" name="DirectWall"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r></w:p>
                <w:p/>
                <w:p><w:r><w:t>Text after empty</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdTb", 1_270_000, 762_000, 0, "")
    );
    let layout2 = layout_pkg(&build_pkg(
        &doc_direct_empty,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let paras2 = page_paragraphs(&layout2, 0);
    assert_eq!(paras2.len(), 3);
    assert!(
        paras2[0].content_rect.y0 >= 131.5,
        "anchor-only para itself must clear wrapTopAndBottom [72, 132], got y0={}",
        paras2[0].content_rect.y0
    );
    assert!(
        paras2[1].content_rect.y0 >= 131.5
            && paras2[1].content_rect.y0 >= paras2[0].content_rect.y1 - 0.1,
        "empty para directly after wrapTopAndBottom must clear [72, 132], got y0={}",
        paras2[1].content_rect.y0
    );
}

#[test]
fn wrap_reflow_respects_keep_lines_widow_control_and_tab_expansion() {
    let png = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/wrap3.png",
        rel_id: Some("rIdW3"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/wrap3.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png,
    }];

    // 1. Tab expansion inside a wrapped segment:
    //    wrapSquare anchor occupies x=72..172 (rel 0..100pt, h=80pt). Col width = 468pt.
    //    Custom tab stop at rel 380pt (7600 twips). "Tag" + <w:tab/> leaves only 88pt before col right,
    //    so "LongWordExceedingRemainingTabSpaceAfter380pt" must wrap onto line 2 instead of fitting on line 1.
    let doc_tab = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="7600"/></w:tabs></w:pPr>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1270000" cy="1016000"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="71" name="TabWrap"/>
                            {}
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t>Tag</w:t><w:tab/><w:t xml:space="preserve">WordOne WordTwo WordThree WordFour</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdW3", 1_270_000, 1_016_000, 0, "")
    );
    let tab_layout = layout_pkg(&build_pkg(
        &doc_tab,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    let tab_para = page_paragraphs(&tab_layout, 0)[0];
    assert!(
        tab_para.lines.len() >= 2,
        "tab advance to 380pt inside wrapped segment must force following words to wrap onto line 2, got {} lines",
        tab_para.lines.len()
    );
    assert!(tab_para.lines[0].rect.x0 >= 171.5);

    // 2. keepLines + widowControl inside wrap-reflow near page bottom (pgSz h=288pt, usable 144pt).
    let mut filler = String::new();
    for i in 1..=8 {
        filler.push_str(&format!(
            r#"<w:p><w:r><w:t>Side filler line {i} beside square anchor.</w:t></w:r></w:p>"#
        ));
    }
    let wrapped_4_lines =
        "Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu ".repeat(3);
    let doc_keep_wrapped = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="1778000"/>
                        <wp:wrapSquare wrapText="bothSides"/>
                        <wp:docPr id="72" name="TallSideAnchor"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Top line beside anchor.</w:t></w:r></w:p>
                {filler}
                <w:p><w:pPr><w:keepLines/></w:pPr><w:r><w:t>{wrapped_4_lines}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="5760"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdW3", 1_270_000, 1_778_000, 0, "")
    );
    let kl_wrap = layout_pkg(&build_pkg(
        &doc_keep_wrapped,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert_eq!(kl_wrap.pages.len(), 2);
    let kl_last_p = page_paragraphs(&kl_wrap, 1)[0];
    assert!(
        kl_last_p.keep_lines && kl_last_p.lines.len() >= 3,
        "keepLines wrapped paragraph must move intact to page 1"
    );

    // 3. widowControl prevents leaving a 1-line orphan on page 0 when splitting a wrapped paragraph.
    let doc_widow_wrapped = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing>
                    <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="1270000" cy="1778000"/>
                        <wp:wrapSquare wrapText="bothSides"/>
                        <wp:docPr id="73" name="WidowSideAnchor"/>
                        {}
                    </wp:anchor>
                </w:drawing></w:r><w:r><w:t>Top line beside anchor.</w:t></w:r></w:p>
                {filler}
                <w:p><w:r><w:t>Second side line leaving room for at most one wrapped line before bottom.</w:t></w:r></w:p>
                <w:p><w:pPr><w:widowControl/></w:pPr><w:r><w:t>{wrapped_4_lines}</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="5760"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdW3", 1_270_000, 1_778_000, 0, "")
    );
    let w_wrap = layout_pkg(&build_pkg(
        &doc_widow_wrapped,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert_eq!(w_wrap.pages.len(), 2);
    let w_p1_lines = page_paragraphs(&w_wrap, 1)[0].lines.len();
    assert!(
        w_p1_lines >= 2,
        "widowControl in wrap-reflow must never leave a 1-line orphan/widow, got {w_p1_lines}"
    );
    // And verify the wrapped paragraph never left just 1 orphan line on page 0.
    let p0_paras = page_paragraphs(&w_wrap, 0);
    if p0_paras.last().unwrap().paragraph_id == page_paragraphs(&w_wrap, 1)[0].paragraph_id {
        assert!(p0_paras.last().unwrap().lines.len() >= 2);
    }
}

#[test]
fn wrap_reflow_widow_control_pullback_preserves_full_text_and_moves_line_cleanly() {
    let png = png_header_bytes(40, 20);
    let extras = [ExtraPart {
        part_path: "word/media/wdp.png",
        rel_id: Some("rIdWdp"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/wdp.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png,
    }];

    // Single-run paragraph with 36 indexed words so 3 lines (~330pt each beside a 120pt-wide
    // wrapSquare obstacle -> 348pt available) initially fit on page 0 (`y = 108..216pt` inside
    // 144pt usable height after 1 x 36pt lead line), leaving 1 trailing line on page 1.
    // Widow pullback moves line 3 onto page 1, where line 3 + line 4 (~530pt > 468pt) wrap to >= 2
    // lines without losing any text.
    let words: Vec<String> = (1..=36).map(|i| format!("tok{i:02}x")).collect();
    let full_text = words.join(" ");
    let full_utf16: Vec<u16> = full_text.encode_utf16().collect();

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:spacing w:line="720" w:lineRule="exact"/></w:pPr>
                    <w:r><w:drawing>
                        <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                            <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1524000" cy="1828800"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <wp:docPr id="81" name="WidowPullbackAnchor"/>
                            {}
                        </wp:anchor>
                    </w:drawing></w:r>
                    <w:r><w:t>Lead.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:widowControl/><w:spacing w:line="720" w:lineRule="exact"/></w:pPr>
                    <w:r><w:t>{full_text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="5760"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        pic_graphic_xml("rIdWdp", 1_524_000, 1_828_800, 0, "")
    );
    let layout = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    ));
    assert_eq!(
        layout.pages.len(),
        2,
        "expected pullback split across 2 pages"
    );

    let p0_para = page_paragraphs(&layout, 0)
        .into_iter()
        .last()
        .expect("page 0 wrapped paragraph");
    let p1_para = page_paragraphs(&layout, 1)[0];
    assert_eq!(
        p0_para.paragraph_id, p1_para.paragraph_id,
        "paragraph must split across page 0 and page 1"
    );
    assert_eq!(
        p0_para.lines.len(),
        2,
        "widowControl pullback must leave 1 fewer line (2 instead of 3) on page 0"
    );
    assert!(
        p1_para.lines.len() >= 2,
        "widowControl pullback must place >= 2 lines on page 1, got {}",
        p1_para.lines.len()
    );

    let mut laid_out = String::new();
    let mut covered_utf16 = 0u32;
    let mut total_glyphs = 0usize;
    for line in p0_para.lines.iter().chain(p1_para.lines.iter()) {
        for run in line.runs.iter() {
            assert_eq!(
                run.utf16_start, covered_utf16,
                "gap or duplicate in laid-out UTF-16 offsets at {covered_utf16}"
            );
            let end = (run.utf16_start + run.utf16_len) as usize;
            let piece = String::from_utf16(&full_utf16[run.utf16_start as usize..end])
                .expect("valid utf16 slice");
            laid_out.push_str(&piece);
            covered_utf16 += run.utf16_len;
            total_glyphs += run.glyphs.len();
        }
    }
    assert_eq!(
        laid_out, full_text,
        "widowControl pullback must preserve 100% of paragraph text"
    );
    assert!(total_glyphs >= full_text.len());
}

#[test]
fn svg_probe_rejects_mixed_css_urls_style_imports_and_funciri_attributes() {
    // 1. Mixed local + external url(...) in inline style attribute must not bypass detection.
    let svg_mixed_style = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60">
        <defs><clipPath id="c"><rect width="60" height="60"/></clipPath></defs>
        <rect width="60" height="60" style="clip-path:url(#c); fill:url(https://evil.example/grad.svg#g)"/>
    </svg>"##;
    let probed_mixed = probe_svg_dimensions(svg_mixed_style).expect("mixed style outer dims");
    assert_eq!(probed_mixed.rejected_external_refs, 1);

    // 2. Pure local fragment + allowed inline raster data URI in style/presentation attrs stays clean.
    let svg_safe_local = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60">
        <style>/* url(https://ignored.example/in-comment) */ .safe { clip-path: url(#c); }</style>
        <defs>
            <clipPath id="c"><rect width="60" height="60"/></clipPath>
            <linearGradient id="g"><stop offset="0%" stop-color="red"/></linearGradient>
        </defs>
        <rect width="60" height="60" fill="url(#g)" style="clip-path:url(#c); background:url('data:image/png;base64,AAAA')"/>
    </svg>"##;
    let probed_safe = probe_svg_dimensions(svg_safe_local).expect("safe local SVG dims");
    assert_eq!(probed_safe.rejected_external_refs, 0);

    // 3. <style> element scanning catches @import "..." / '...' / url(...) and property url(...).
    let svg_style_tag = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
        <style>
            @import "https://evil.example/a.css";
            @import 'http://evil.example/b.css';
            @import /*c*/ url(https://evil.example/c.css);
            .box { mask: url("https://evil.example/mask.svg#m"); filter: url(#localOnly); }
        </style>
        <rect class="box" width="50" height="50"/>
    </svg>"##;
    let probed_style = probe_svg_dimensions(svg_style_tag).expect("style tag SVG dims");
    assert_eq!(probed_style.rejected_external_refs, 4);

    // 4. Every SVG presentation FuncIRI attribute is scanned for external/mixed url(...) targets.
    let svg_funciri = br##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="80">
        <rect width="10" height="10"
            fill="url(#ok) url(https://evil.example/fill)"
            stroke="URL(https://evil.example/stroke)"
            clip-path="url('https://evil.example/clip')"
            mask="url(&quot;https://evil.example/mask&quot;)"
            filter="url(file:///etc/passwd)"
            marker-start="url(http://evil.example/ms)"
            marker-mid="url(//evil.example/mm)"
            marker-end="url(relative.svg#me)"/>
    </svg>"##;
    let probed_funciri = probe_svg_dimensions(svg_funciri).expect("funciri SVG dims");
    assert_eq!(probed_funciri.rejected_external_refs, 8);

    // 5. End-to-end layout with mixed-CSS SVG probes dimensions safely offline.
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}">
            <w:body>
                <w:p><w:r><w:drawing><wp:inline>
                    <wp:extent cx="914400" cy="0"/>
                    <wp:docPr id="90" name="MixedCssSvg"/>
                    <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                        <pic:pic><pic:nvPicPr><pic:cNvPr id="90" name="Svg90"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rIdMixedSvg"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                        <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="0"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &[ExtraPart {
            part_path: "word/media/mixed.svg",
            rel_id: Some("rIdMixedSvg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/mixed.svg"),
            owner_part_rels: None,
            content_type: None,
            bytes: svg_mixed_style.to_vec(),
        }],
    );
    let layout = layout_pkg(&pkg);
    let para = page_paragraphs(&layout, 0)[0];
    let drawing = para.lines[0]
        .spacers
        .iter()
        .find_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some(db),
            _ => None,
        })
        .expect("mixed SVG drawing");
    assert!((drawing.rect.height() - 36.0).abs() < 0.5);
}

#[test]
fn drawingml_textbox_proofing_emits_squiggles_for_inline_and_floating_shapes() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r><w:drawing><wp:inline>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:docPr id="201" name="InlineTbx"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                            <wps:wsp>
                                <wps:cNvSpPr/>
                                <wps:spPr>
                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                </wps:spPr>
                                <wps:txbx><w:txbxContent>
                                    <w:p><w:r><w:t>Hllo wrld</w:t></w:r></w:p>
                                    <w:p><w:r><w:t>Clean text</w:t></w:r></w:p>
                                </w:txbxContent></wps:txbx>
                                <wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r>
                    <w:r><w:drawing><wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                        <wp:positionH relativeFrom="margin"><wp:posOffset>1828800</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="margin"><wp:posOffset>914400</wp:posOffset></wp:positionV>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:wrapNone/>
                        <wp:docPr id="202" name="FloatingTbx"/>
                        <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                            <wps:wsp>
                                <wps:cNvSpPr/>
                                <wps:spPr>
                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                </wps:spPr>
                                <wps:txbx><w:txbxContent>
                                    <w:p><w:r><w:t>Hte anchor typo</w:t></w:r></w:p>
                                </w:txbxContent></wps:txbx>
                                <wps:bodyPr lIns="91440" tIns="45720" rIns="91440" bIns="45720"/>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:anchor></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &settings_with_mode(15), &[]);
    let measurer = bundled_measurer();
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout with proof");

    let p0 = page_paragraphs(&layout, 0)[0];
    let inline_db = p0.lines[0]
        .spacers
        .iter()
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some(db),
            _ => None,
        })
        .expect("inline textbox drawing");
    assert_eq!(inline_db.textbox_blocks.len(), 2);
    let BlockBox::Paragraph(in_tbx_p0) = &inline_db.textbox_blocks[0] else {
        panic!("expected paragraph 0 in inline textbox");
    };
    let BlockBox::Paragraph(in_tbx_p1) = &inline_db.textbox_blocks[1] else {
        panic!("expected paragraph 1 in inline textbox");
    };
    assert_ne!(in_tbx_p0.paragraph_id, in_tbx_p1.paragraph_id);
    assert!(
        !in_tbx_p0.proof_spans.is_empty(),
        "inline textbox typo must produce proof_spans"
    );
    assert!(
        !in_tbx_p0.proof_squiggles.is_empty() && !in_tbx_p0.lines[0].proof_squiggles.is_empty(),
        "inline textbox typo must attach squiggles to paragraph and line"
    );
    assert!(in_tbx_p1.proof_spans.is_empty());
    assert!(in_tbx_p0.proof_squiggles[0].x_pt >= inline_db.rect.x0);

    let float_db = layout.pages[0].floating_anchors[0]
        .drawing
        .as_ref()
        .expect("floating textbox drawing");
    let BlockBox::Paragraph(fl_tbx_p) = &float_db.textbox_blocks[0] else {
        panic!("expected paragraph in floating textbox");
    };
    assert!(
        !fl_tbx_p.proof_spans.is_empty(),
        "floating textbox typo must produce proof_spans"
    );
    assert!(
        !fl_tbx_p.proof_squiggles.is_empty() && !fl_tbx_p.lines[0].proof_squiggles.is_empty(),
        "floating textbox typo must attach squiggles to paragraph and line"
    );
    assert!(fl_tbx_p.proof_squiggles[0].x_pt >= float_db.rect.x0);
}

#[test]
fn omml_group_chr_and_deg_hide_boolean_variants() {
    let underbrace = r#"<m:oMath><m:groupChr><m:groupChrPr><m:pos m:val="bot"/></m:groupChrPr><m:e><m:r><m:t>a+b</m:t></m:r></m:e></m:groupChr></m:oMath>"#;
    let overbrace = r#"<m:oMath><m:groupChr><m:groupChrPr><m:chr m:val="&#x23DE;"/><m:pos m:val="top"/></m:groupChrPr><m:e><m:r><m:t>a+b</m:t></m:r></m:e></m:groupChr></m:oMath>"#;
    let bar_ref = r#"<m:oMath><m:bar><m:barPr><m:pos m:val="top"/></m:barPr><m:e><m:r><m:t>a+b</m:t></m:r></m:e></m:bar></m:oMath>"#;
    let group_vert_bot = r#"<m:oMath><m:groupChr><m:groupChrPr><m:pos m:val="bot"/><m:vertJc m:val="bot"/></m:groupChrPr><m:e><m:r><m:t>a+b</m:t></m:r></m:e></m:groupChr></m:oMath>"#;
    let rad_deg_empty = r#"<m:oMath><m:rad><m:radPr><m:degHide/></m:radPr><m:deg><m:r><m:t>3</m:t></m:r></m:deg><m:e><m:r><m:t>x</m:t></m:r></m:e></m:rad></m:oMath>"#;
    let rad_deg_true = r#"<m:oMath><m:rad><m:radPr><m:degHide m:val="true"/></m:radPr><m:deg><m:r><m:t>3</m:t></m:r></m:deg><m:e><m:r><m:t>x</m:t></m:r></m:e></m:rad></m:oMath>"#;
    let rad_deg_false = r#"<m:oMath><m:rad><m:radPr><m:degHide m:val="false"/></m:radPr><m:deg><m:r><m:t>3</m:t></m:r></m:deg><m:e><m:r><m:t>x</m:t></m:r></m:e></m:rad></m:oMath>"#;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
            <w:body>
                <w:p>{underbrace}</w:p>
                <w:p>{overbrace}</w:p>
                <w:p>{bar_ref}</w:p>
                <w:p>{group_vert_bot}</w:p>
                <w:p>{rad_deg_empty}</w:p>
                <w:p>{rad_deg_true}</w:p>
                <w:p>{rad_deg_false}</w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let layout = layout_pkg(&build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &[],
    ));
    let paras = page_paragraphs(&layout, 0);
    let math_of = |p_idx: usize| match &paras[p_idx].lines[0].spacers[0].kind {
        InlineSpacerKind::Equation(Some(m)) => m,
        _ => panic!("expected Equation at paragraph {p_idx}"),
    };

    let ub = math_of(0);
    let ob = math_of(1);
    let bar = math_of(2);
    let ub_bot = math_of(3);
    assert!(
        !ub.paths.is_empty() && ub.rules.is_empty(),
        "underbrace must render brace BezPath rather than delegating to m:bar"
    );
    assert!(
        !ob.paths.is_empty() && ob.rules.is_empty(),
        "overbrace must render brace BezPath"
    );
    assert!(!bar.rules.is_empty() && bar.paths.is_empty());
    assert_ne!(ub.paths[0], ob.paths[0]);
    assert!(
        ub.descent_pt > ob.descent_pt && ob.ascent_pt > ub.ascent_pt,
        "pos=bot must expand descent while pos=top expands ascent"
    );
    assert!(
        ub_bot.ascent_pt > ub.ascent_pt,
        "vertJc=bot with pos=bot must lift base above baseline"
    );

    let r_empty = math_of(4);
    let r_true = math_of(5);
    let r_false = math_of(6);
    assert_eq!(
        r_empty.runs.len(),
        1,
        "<m:degHide/> must hide degree run '3'"
    );
    assert_eq!(
        r_true.runs.len(),
        1,
        "degHide='true' must hide degree run '3'"
    );
    assert_eq!(
        r_false.runs.len(),
        2,
        "degHide='false' must keep degree run '3'"
    );
    assert!((r_empty.rect.width() - r_true.rect.width()).abs() < 1e-6);
    assert!(
        r_false.rect.width() > r_true.rect.width(),
        "visible degree must widen radical box"
    );
}

fn collect_all_inline_drawings(
    layout: &DocumentLayout,
) -> Vec<std::sync::Arc<rocx_layout::DrawingBox>> {
    let mut out = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    for line in p.lines.iter() {
                        for sp in line.spacers.iter() {
                            if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                                out.push(db.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn find_inline_drawing_box(
    layout: &DocumentLayout,
    target_id: rocx_contracts::NodeId,
) -> std::sync::Arc<rocx_layout::DrawingBox> {
    collect_all_inline_drawings(layout)
        .into_iter()
        .find(|db| db.node_id == target_id)
        .unwrap_or_else(|| panic!("drawing {:?} not found", target_id))
}

fn verify_24_preset_shapes_and_dashes() {
    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};

    let mut all_presets: Vec<&'static str> = ShapePresetKind::ALL
        .iter()
        .map(|k| k.as_prst_str())
        .collect();
    all_presets.extend(["straightConnector1", "snip1Rect", "wedgeRoundRectCallout"]);

    let mut shape_paras = String::new();
    let dashes = ["solid", "dash", "dot", "dashDot"];
    for (idx, prst) in all_presets.iter().enumerate() {
        let dash = dashes[idx % dashes.len()];
        shape_paras.push_str(&format!(
            r#"<w:p><w:r><w:drawing><wp:inline>
                <wp:extent cx="914400" cy="685800"/>
                <wp:docPr id="{}" name="Shp{idx}"/>
                <a:graphic><a:graphicData uri="{WPS_NS}">
                    <wps:wsp>
                        <wps:cNvSpPr/>
                        <wps:spPr>
                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="685800"/></a:xfrm>
                            <a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom>
                            <a:solidFill><a:srgbClr val="336699"/></a:solidFill>
                            <a:ln w="12700"><a:solidFill><a:srgbClr val="112233"/></a:solidFill><a:prstDash val="{dash}"/></a:ln>
                        </wps:spPr>
                        <wps:bodyPr/>
                    </wps:wsp>
                </a:graphicData></a:graphic>
            </wp:inline></w:drawing></w:r></w:p>"#,
            idx + 1
        ));
    }
    let shapes_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>{shape_paras}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body>
        </w:document>"#
    );
    let shapes_pkg = build_pkg(&shapes_doc, &default_styles(), &settings_with_mode(15), &[]);
    let shapes_layout = layout_pkg(&shapes_pkg);
    let shape_boxes = collect_all_inline_drawings(&shapes_layout);
    assert_eq!(shape_boxes.len(), all_presets.len());

    let rect_path = shape_boxes[0]
        .vector_path
        .as_ref()
        .unwrap()
        .elements()
        .to_vec();
    let expected_dashes = [
        ShapeStrokeDash::Solid,
        ShapeStrokeDash::Dash,
        ShapeStrokeDash::Dot,
        ShapeStrokeDash::DashDot,
    ];
    for (idx, db) in shape_boxes.iter().enumerate() {
        let vp = db
            .vector_path
            .as_ref()
            .unwrap_or_else(|| panic!("preset {} missing BezPath", all_presets[idx]));
        assert!(
            !vp.elements().is_empty(),
            "preset {} emitted empty BezPath",
            all_presets[idx]
        );
        if idx > 0 {
            assert_ne!(
                vp.elements(),
                rect_path.as_slice(),
                "preset {} must have distinct geometry from rect",
                all_presets[idx]
            );
        }
        assert_eq!(db.stroke_dash, expected_dashes[idx % 4]);
    }
}

fn verify_linked_textbox_overflow_and_d12_parity() {
    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
    use rocx_layout::{IncrementalLayoutCache, layout_document_incremental};
    use rocx_store::{
        ShapeInsertSpec, ShapeVerticalAnchor, StoryScope, TreeDocOp, TreePackageStore,
    };

    let base_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p><w:r><w:t>Page 1 host</w:t></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Page 2 host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let base_pkg = build_pkg(&base_doc, &default_styles(), &settings_with_mode(15), &[]);
    let mut store = TreePackageStore::new(base_pkg);
    let p0 = store.body().index().paragraphs()[0];
    let p1 = store.body().index().paragraphs()[1];

    let long_text = "Alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform victor whiskey xray yankee zulu";
    let insert_box = |s: &mut TreePackageStore, para_id, w, h, name: &str, txt: Option<&str>| {
        s.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertShape {
                paragraph_id: para_id,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: w,
                    height_emu: h,
                    name: name.to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: txt.map(ToOwned::to_owned),
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap()
        .created_nodes[0]
    };

    let box1_id = insert_box(
        &mut store,
        p0,
        1_828_800,
        457_200,
        "HeadBox",
        Some(long_text),
    );
    let unlinked_layout = layout_pkg(store.package());
    let db1_unlinked = find_inline_drawing_box(&unlinked_layout, box1_id);
    assert!(db1_unlinked.has_overflow);
    assert_eq!(db1_unlinked.linked_txbx_id, None);

    let box2_id = insert_box(&mut store, p1, 1_143_000, 2_286_000, "FollowerBox", None);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::LinkTextBoxes {
                source_drawing_id: box1_id,
                target_drawing_id: box2_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let snap0 = store.snapshot();
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).unwrap();
    let inc0 =
        layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None).unwrap();
    assert_eq!(full0.pages.len(), 2);
    assert_eq!(full0.pages[0].content_hash(), inc0.pages[0].content_hash());
    assert_eq!(full0.pages[1].content_hash(), inc0.pages[1].content_hash());

    let db1 = find_inline_drawing_box(&full0, box1_id);
    let db2 = find_inline_drawing_box(&full0, box2_id);
    assert!(db1.linked_txbx_id.is_some());
    assert_eq!(db1.linked_txbx_seq, Some(0));
    assert!(!db1.has_overflow);
    assert_eq!(db2.linked_txbx_id, db1.linked_txbx_id);
    assert_eq!(db2.linked_txbx_seq, Some(1));
    assert!(!db2.has_overflow);
    let BlockBox::Paragraph(tb1_p) = &db1.textbox_blocks[0] else {
        panic!("expected paragraph in box1");
    };
    let BlockBox::Paragraph(tb2_p) = &db2.textbox_blocks[0] else {
        panic!("expected paragraph in box2");
    };
    let max_line_w1 = tb1_p
        .lines
        .iter()
        .map(|l| l.rect.width())
        .fold(0.0_f64, f64::max);
    let max_line_w2 = tb2_p
        .lines
        .iter()
        .map(|l| l.rect.width())
        .fold(0.0_f64, f64::max);
    assert!(max_line_w2 <= 90.0 - 14.3 && max_line_w1 > max_line_w2);

    let chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::UpdateShapeStyle {
                drawing_id: box1_id,
                update: rocx_store::ShapeUpdateSpec {
                    body_text: Some(format!(
                        "{long_text} EXTRA WORD ONE TWO THREE FOUR FIVE SIX"
                    )),
                    ..Default::default()
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let snap1 = store.snapshot();
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).unwrap();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg))
        .unwrap();
    assert_eq!(full1.pages[0].content_hash(), inc1.pages[0].content_hash());
    assert_eq!(full1.pages[1].content_hash(), inc1.pages[1].content_hash());

    // Unlink Box 2 and confirm full vs incremental parity for both boxes.
    let unlink_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::UnlinkTextBox {
                drawing_id: box2_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let snap2 = store.snapshot();
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).unwrap();
    let inc2 = layout_document_incremental(
        &snap2,
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&unlink_chg),
    )
    .unwrap();
    assert_eq!(full2.pages[0].content_hash(), inc2.pages[0].content_hash());
    assert_eq!(full2.pages[1].content_hash(), inc2.pages[1].content_hash());
    let db1_after_unlink = find_inline_drawing_box(&inc2, box1_id);
    let db2_after_unlink = find_inline_drawing_box(&inc2, box2_id);
    assert_eq!(db1_after_unlink.linked_txbx_id, None);
    assert_eq!(db1_after_unlink.linked_txbx_seq, None);
    assert!(db1_after_unlink.has_overflow);
    assert_eq!(db2_after_unlink.linked_txbx_id, None);
    let follower_has_text = db2_after_unlink.textbox_blocks.iter().any(|b| match b {
        BlockBox::Paragraph(p) => !p.lines.is_empty(),
        _ => true,
    });
    assert!(!follower_has_text);

    // Terminal chain-tail overflow: when Box 2 is also short, Box 1 passes overflow cleanly
    // (has_overflow == false) and Box 2 marks terminal has_overflow == true.
    let p_tail = insert_box(
        &mut store,
        p0,
        1_828_800,
        457_200,
        "ShortHead",
        Some(long_text),
    );
    let f_tail = insert_box(&mut store, p1, 1_828_800, 457_200, "ShortFollower", None);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::LinkTextBoxes {
                source_drawing_id: p_tail,
                target_drawing_id: f_tail,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let tail_layout = layout_pkg(store.package());
    let db_tail_head = find_inline_drawing_box(&tail_layout, p_tail);
    let db_tail_end = find_inline_drawing_box(&tail_layout, f_tail);
    assert!(!db_tail_head.has_overflow);
    assert!(db_tail_end.has_overflow);
    assert!(!db_tail_end.textbox_blocks.is_empty());
}

fn verify_stale_unlinked_box_prefix_reuse() {
    use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};
    use rocx_layout::{IncrementalLayoutCache, layout_document_incremental};
    use rocx_store::{
        ShapeInsertSpec, ShapeVerticalAnchor, StoryScope, TreeDocOp, TreePackageStore,
    };

    // Layout across 2 pages where Page 0 has head `box1`, and Page 1 begins with clean separator
    // paragraphs before follower `box2` so deleting `box2` leaves `box1` + Page 0 prefix-reused.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p><w:r><w:t>Page 0 host</w:t></w:r></w:p>
                <w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>Page 1 sep A</w:t></w:r></w:p>
                <w:p><w:r><w:t>Page 1 sep B</w:t></w:r></w:p>
                <w:p><w:r><w:t>Page 1 sep C</w:t></w:r></w:p>
                <w:p><w:r><w:t>Page 1 follower host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc, &default_styles(), &settings_with_mode(15), &[]);
    let mut store = TreePackageStore::new(pkg);
    let paras = store.body().index().paragraphs().to_vec();
    let (p_head, p_follower) = (paras[0], paras[4]);
    let long_text = "Alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform";

    let insert_box = |s: &mut TreePackageStore, pid, h, name: &str, txt: Option<&str>| {
        s.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertShape {
                paragraph_id: pid,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: 1_828_800,
                    height_emu: h,
                    name: name.to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: txt.map(ToOwned::to_owned),
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap()
        .created_nodes[0]
    };

    let head_id = insert_box(&mut store, p_head, 457_200, "PrefixHead", Some(long_text));
    let follower_id = insert_box(&mut store, p_follower, 1_828_800, "PrefixFollower", None);
    store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::LinkTextBoxes {
                source_drawing_id: head_id,
                target_drawing_id: follower_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let snap0 = store.snapshot();
    let inc0 =
        layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None).unwrap();
    assert_eq!(inc0.pages.len(), 2);
    assert!(
        find_inline_drawing_box(&inc0, head_id)
            .linked_txbx_id
            .is_some()
    );

    // Delete ONLY the follower drawing on Page 1 so Page 0 (holding stale linked `head_id`) is prefix-reused.
    let del_chg = store
        .transact_story(
            StoryScope::Body,
            [TreeDocOp::DeleteDrawing {
                drawing_id: follower_id,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let snap1 = store.snapshot();
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).unwrap();
    let inc1 =
        layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&del_chg))
            .unwrap();

    assert!(
        cache
            .last_stats()
            .is_some_and(|s| s.prefix_pages_reused >= 1),
        "Page 0 must be prefix-reused so `settle_stale_unlinked_box` runs on stale cached head; stats={:?}",
        cache.last_stats()
    );
    assert_eq!(full1.pages.len(), inc1.pages.len());
    for i in 0..full1.pages.len() {
        assert_eq!(full1.pages[i].content_hash(), inc1.pages[i].content_hash());
    }
    let db_head = find_inline_drawing_box(&inc1, head_id);
    assert_eq!(db_head.linked_txbx_id, None);
    assert_eq!(db_head.linked_txbx_seq, None);
    assert!(db_head.has_overflow);
}

#[test]
fn preset_shapes_and_linked_textbox_overflow_layout_deterministically() {
    assert_eq!(rocx_layout::MAX_LINKED_TEXTBOX_CHAIN, 32);
    verify_24_preset_shapes_and_dashes();
    verify_linked_textbox_overflow_and_d12_parity();
    verify_stale_unlinked_box_prefix_reuse();
}

#[test]
fn smartart_all_six_layouts_synthesize_deterministically() {
    use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_layout::{
        DiagramShapeBox, IncrementalLayoutCache, LayoutOptions, layout_document_full,
        layout_document_incremental,
    };
    use rocx_store::{
        SmartArtNode, SmartArtNodeRole, SmartArtSpec, StoryScope, TransactionOptions, TreeDocOp,
        TreePackageStore,
    };

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();

    for (idx, layout_kind) in [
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
    ]
    .into_iter()
    .enumerate()
    {
        let palette = [
            SmartArtColorPalette::Accent1,
            SmartArtColorPalette::Colorful,
            SmartArtColorPalette::Accent2,
            SmartArtColorPalette::Accent3,
            SmartArtColorPalette::Monochrome,
            SmartArtColorPalette::HighContrast,
        ][idx % 6];
        let pkg = OoxmlPackage::new_blank();
        let mut store = TreePackageStore::new(pkg);
        let p0 = store.body().index().paragraphs()[0];
        let spec = SmartArtSpec {
            layout: layout_kind,
            palette,
            width_emu: 3_657_600,
            height_emu: 2_286_000,
            nodes: vec![
                SmartArtNode {
                    id: "n1".to_owned(),
                    label: "Alpha".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: vec![SmartArtNode {
                        id: "n1a".to_owned(),
                        label: "Sub A".to_owned(),
                        role: SmartArtNodeRole::Assistant,
                        children: Vec::new(),
                    }],
                },
                SmartArtNode {
                    id: "n2".to_owned(),
                    label: "Beta".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n3".to_owned(),
                    label: "Gamma".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "n4".to_owned(),
                    label: "Delta".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        };
        let chg = store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertSmartArt {
                    paragraph_id: p0,
                    offset: 0,
                    spec,
                    anchor: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert smartart");
        let did = chg.created_nodes[0];
        let snap = store.snapshot();
        let full = layout_document_full(&snap, &measurer, None, &opts).expect("full");
        let mut cache = IncrementalLayoutCache::new();
        let inc = layout_document_incremental(&snap, &measurer, None, &opts, &mut cache, None)
            .expect("inc");
        assert_eq!(full.pages[0].content_hash(), inc.pages[0].content_hash());

        let db = find_inline_drawing_box(&full, did);
        let shapes: &[DiagramShapeBox] = &db.diagram_shapes;
        assert!(!shapes.is_empty(), "expected shapes for {layout_kind:?}");
        for shape in shapes {
            assert!(shape.rect.x0.is_finite() && shape.rect.y0.is_finite());
            assert!(shape.rect.x1.is_finite() && shape.rect.y1.is_finite());
            assert!(shape.stroke_width_pt.is_finite());
        }
    }
}

#[test]
fn smartart_external_word_locat_asst_and_multicat_parts_layout_cleanly() {
    use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_LAYOUT,
        DGM_NS, NodeKind, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_LAYOUT,
        read_smartart_spec,
    };

    let data_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}">
            <dgm:ptLst>
                <dgm:pt modelId="{{DOC}}" type="doc">
                    <dgm:prSet loTypeId="urn:microsoft.com/office/officeart/2005/8/layout/radial2" loCatId="cycle" csTypeId="urn:microsoft.com/office/officeart/2005/8/colors/accent4_1" csCatId="colorful"/>
                </dgm:pt>
                <dgm:pt modelId="{{N1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Core</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{A1}}" type="asst"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Assistant</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{N2}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Orbit</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{P1}}" type="pres"><dgm:t><a:bodyPr/><a:p><a:r><a:t>IgnoredPres</a:t></a:r></a:p></dgm:t></dgm:pt>
            </dgm:ptLst>
            <dgm:cxnLst>
                <dgm:cxn modelId="{{C1}}" type="parOf" srcId="{{DOC}}" destId="{{N1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C2}}" type="parOf" srcId="{{DOC}}" destId="{{N2}}" srcOrd="1"/>
                <dgm:cxn modelId="{{C3}}" type="parOf" srcId="{{N1}}" destId="{{A1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C4}}" type="presOf" srcId="{{N1}}" destId="{{P1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C5}}" type="parTrans" srcId="{{N1}}" destId="{{N2}}" srcOrd="0"/>
            </dgm:cxnLst>
        </dgm:dataModel>"#
    );
    let layout_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:layoutDef xmlns:dgm="{DGM_NS}" uniqueId="urn:microsoft.com/office/officeart/2005/8/layout/radial2">
            <dgm:title val="Radial Custom"/>
            <dgm:catLst><dgm:cat type="other" pri="1000"/><dgm:cat type="cycle" pri="2000"/></dgm:catLst>
        </dgm:layoutDef>"#
    );
    let colors_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:colorsDef xmlns:dgm="{DGM_NS}" uniqueId="urn:microsoft.com/office/officeart/2005/8/colors/accent4_1">
            <dgm:title val="Custom Hues"/>
            <dgm:catLst><dgm:cat type="other" pri="1000"/><dgm:cat type="colorful" pri="2000"/></dgm:catLst>
        </dgm:colorsDef>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:dgm="{DGM_NS}">
            <w:body>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="3657600" cy="2286000"/>
                    <wp:docPr id="77" name="WordSmartArt"/>
                    <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram">
                        <dgm:relIds r:dm="rIdDgmDm" r:lo="rIdDgmLo" r:cs="rIdDgmCs"/>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );

    let extras = [
        ExtraPart {
            part_path: "word/diagrams/data1.xml",
            rel_id: Some("rIdDgmDm"),
            rel_type: Some(REL_TYPE_DIAGRAM_DATA),
            target: Some("diagrams/data1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DATA),
            bytes: data_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/layout1.xml",
            rel_id: Some("rIdDgmLo"),
            rel_type: Some(REL_TYPE_DIAGRAM_LAYOUT),
            target: Some("diagrams/layout1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_LAYOUT),
            bytes: layout_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/colors1.xml",
            rel_id: Some("rIdDgmCs"),
            rel_type: Some(REL_TYPE_DIAGRAM_COLORS),
            target: Some("diagrams/colors1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_COLORS),
            bytes: colors_xml.into_bytes(),
        },
    ];

    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.part(&main_id).expect("main part");
    let mut stack = vec![&main_part.root];
    let mut found_drawing = None;
    while let Some(el) = stack.pop() {
        if el.kind == NodeKind::Drawing {
            found_drawing = Some(el.id);
            break;
        }
        for c in &el.children {
            if let Some(ce) = c.as_element() {
                stack.push(ce);
            }
        }
    }
    let drawing_id = found_drawing.expect("drawing node");
    let spec = read_smartart_spec(&pkg, &main_id, drawing_id).expect("parsed external smartart");

    assert_eq!(spec.layout, SmartArtLayoutKind::BasicCycle);
    assert_eq!(spec.palette, SmartArtColorPalette::Colorful);
    assert_eq!(spec.nodes.len(), 2);
    assert_eq!(spec.nodes[0].label, "Core");
    assert_eq!(spec.nodes[0].children.len(), 1);
    assert_eq!(spec.nodes[0].children[0].label, "Assistant");
    assert_eq!(spec.nodes[1].label, "Orbit");

    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let db = find_inline_drawing_box(&layout, drawing_id);
    assert!(!db.diagram_shapes.is_empty());
}

#[test]
fn ole_and_media_cards_lay_out_and_paint_deterministically() {
    use rocx_layout::{
        AttachmentCardKind, IncrementalLayoutCache, InlineSpacerKind, layout_document_incremental,
    };
    use rocx_store::ops::media_ole::EmbeddedMediaSpec;
    use rocx_store::{OoxmlPackage, TreeDocOp, TreeDocumentStore};

    let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
    let p0 = store.index().paragraphs()[0];
    let p_tail = store
        .transact([TreeDocOp::SplitParagraph {
            paragraph_id: p0,
            offset: 0,
            tail_style_id: None,
        }])
        .expect("split para")
        .created_nodes[0];
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p_tail,
            offset: 0,
            text: "Following text".to_owned(),
        }])
        .expect("insert tail text");

    store
        .transact([
            TreeDocOp::InsertOleObject {
                paragraph_id: p0,
                offset: 0,
                filename: "invoice.pdf".to_owned(),
                bytes: b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".to_vec(),
                prog_id: None,
                display_as_icon: true,
            },
            TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: p0,
                offset: 1,
                spec: EmbeddedMediaSpec::LocalMedia {
                    filename: "demo.mp4".to_owned(),
                    bytes: b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
                    label: Some("Demo Video".to_owned()),
                    width_emu: None,
                    height_emu: None,
                    poster_image: None,
                    anchor: None,
                },
            },
        ])
        .expect("insert ole and video");

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::default();
    let full_a =
        layout_document_full(store.package(), &measurer, None, &opts).expect("full layout a");
    let full_b =
        layout_document_full(store.package(), &measurer, None, &opts).expect("full layout b");
    let _ = layout_document_incremental(store.package(), &measurer, None, &opts, &mut cache, None)
        .expect("seed incremental cache");
    assert_eq!(full_a.pages.len(), 1);
    assert_eq!(
        full_a.pages[0].content_hash(),
        full_b.pages[0].content_hash(),
        "OLE & media cards must hash deterministically"
    );

    let BlockBox::Paragraph(para_box) = &full_a.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph box");
    };
    let mut found_ole = false;
    let mut found_video = false;
    for line in para_box.lines.iter() {
        for sp in line.spacers.iter() {
            match &sp.kind {
                InlineSpacerKind::AttachmentCard(card) => {
                    assert_eq!(card.kind, AttachmentCardKind::OleObject);
                    assert_eq!(card.label.as_ref(), "invoice.pdf");
                    assert_eq!(card.kind_badge.as_ref(), "PDF");
                    assert!(card.rect.width() > 0.0 && card.rect.height() > 0.0);
                    found_ole = true;
                }
                InlineSpacerKind::InlineDrawing(Some(db)) => {
                    if let Some(card) = &db.attachment_card {
                        assert_eq!(card.kind, AttachmentCardKind::Video);
                        assert_eq!(card.label.as_ref(), "Demo Video");
                        assert_eq!(card.kind_badge.as_ref(), "MP4");
                        assert!(card.rect.width() > 0.0 && card.rect.height() > 0.0);
                        found_video = true;
                    }
                }
                _ => {}
            }
        }
    }
    assert!(
        found_ole,
        "expected laid out InlineAttachmentCard for <w:object>"
    );
    assert!(
        found_video,
        "expected laid out poster AttachmentCard on DrawingBox"
    );

    // D12 incremental layout parity when editing the following paragraph.
    let edit = store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p_tail,
            offset: 0,
            text: "Updated ".to_owned(),
        }])
        .expect("edit tail");
    let full_after =
        layout_document_full(store.package(), &measurer, None, &opts).expect("full after edit");
    let inc_after = layout_document_incremental(
        store.package(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&edit),
    )
    .expect("incremental after edit");
    assert_eq!(
        full_after.pages[0].content_hash(),
        inc_after.pages[0].content_hash(),
        "D12 full vs incremental parity must hold with OLE & media cards"
    );
}

#[test]
fn wpc_canvas_and_wgp_group_resolve_all_child_vector_shapes_in_z_order() {
    const WPC_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";
    const WGP_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wpc="{WPC_NS}" xmlns:wgp="{WGP_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline>
                                <wp:extent cx="1080135" cy="207645"/>
                                <wp:docPr id="1" name="CanvasLogo"/>
                                <a:graphic>
                                    <a:graphicData uri="{WPC_NS}">
                                        <wpc:wpc>
                                            <wpc:bg><a:noFill/></wpc:bg>
                                            <wpc:whole><a:ln><a:noFill/></a:ln></wpc:whole>
                                            <wps:wsp>
                                                <wps:cNvPr id="2" name="BackWhite"/>
                                                <wps:spPr>
                                                    <a:xfrm><a:off x="127000" y="25400"/><a:ext cx="254000" cy="127000"/></a:xfrm>
                                                    <a:custGeom>
                                                        <a:pathLst><a:path w="100" h="100">
                                                            <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                                                            <a:lnTo><a:pt x="100" y="0"/></a:lnTo>
                                                            <a:lnTo><a:pt x="100" y="100"/></a:lnTo>
                                                            <a:close/>
                                                        </a:path></a:pathLst>
                                                    </a:custGeom>
                                                    <a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill>
                                                    <a:ln><a:noFill/></a:ln>
                                                </wps:spPr>
                                            </wps:wsp>
                                            <wps:wsp>
                                                <wps:cNvPr id="3" name="FrontBlue"/>
                                                <wps:spPr>
                                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="190500" cy="190500"/></a:xfrm>
                                                    <a:custGeom>
                                                        <a:pathLst><a:path w="200" h="200">
                                                            <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                                                            <a:lnTo><a:pt x="200" y="0"/></a:lnTo>
                                                            <a:lnTo><a:pt x="100" y="200"/></a:lnTo>
                                                            <a:close/>
                                                        </a:path></a:pathLst>
                                                    </a:custGeom>
                                                    <a:solidFill><a:srgbClr val="06376C"/></a:solidFill>
                                                    <a:ln><a:noFill/></a:ln>
                                                </wps:spPr>
                                            </wps:wsp>
                                            <wgp:wgp>
                                                <wgp:cNvGrpSpPr/>
                                                <wgp:grpSpPr>
                                                    <a:xfrm>
                                                        <a:off x="254000" y="0"/>
                                                        <a:ext cx="254000" cy="127000"/>
                                                        <a:chOff x="100" y="50"/>
                                                        <a:chExt cx="200" cy="100"/>
                                                    </a:xfrm>
                                                </wgp:grpSpPr>
                                                <wps:wsp>
                                                    <wps:cNvPr id="4" name="GroupedShape"/>
                                                    <wps:spPr>
                                                        <a:xfrm><a:off x="150" y="75"/><a:ext cx="100" cy="50"/></a:xfrm>
                                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                        <a:solidFill><a:srgbClr val="112233"/></a:solidFill>
                                                    </wps:spPr>
                                                </wps:wsp>
                                            </wgp:wgp>
                                        </wpc:wpc>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                </w:p>
            </w:body>
        </w:document>"#
    );

    let pkg = build_pkg(&doc_xml, &default_styles(), &settings_with_mode(15), &[]);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let p0 = match &layout.pages[0].columns[0].blocks[0] {
        BlockBox::Paragraph(p) => p,
        _ => panic!("expected paragraph"),
    };
    let db = p0.lines[0]
        .spacers
        .iter()
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .expect("inline canvas drawing");

    assert!(
        db.vector_path.is_none(),
        "composite canvas must not duplicate child 0 onto outer vector_path"
    );
    assert_eq!(db.diagram_shapes.len(), 3);
    assert_eq!(
        db.diagram_shapes[0].fill_color,
        Some(RgbColor::new(0xFF, 0xFF, 0xFF))
    );
    assert_eq!(
        db.diagram_shapes[1].fill_color,
        Some(RgbColor::new(0x06, 0x37, 0x6C))
    );
    assert_eq!(
        db.diagram_shapes[2].fill_color,
        Some(RgbColor::new(0x11, 0x22, 0x33))
    );
    assert!(db.diagram_shapes[0].vector_path.is_some());
    assert!(db.diagram_shapes[1].vector_path.is_some());

    // Group maps chOff=(100,50), chExt=(200,100) into off=(254000,0)=20pt, ext=(254000,127000)=(20pt,10pt).
    // Child at (150,75) size (100,50) -> offset (+5pt, +2.5pt) inside group = (25pt, 2.5pt), size (10pt, 5pt).
    let g_shape = &db.diagram_shapes[2];
    assert!(((g_shape.rect.x0 - db.rect.x0) - 25.0).abs() < 1e-3);
    assert!(((g_shape.rect.y0 - db.rect.y0) - 2.5).abs() < 1e-3);
    assert!((g_shape.rect.width() - 10.0).abs() < 1e-3);
    assert!((g_shape.rect.height() - 5.0).abs() < 1e-3);
}

#[test]
fn header_table_cell_anchored_wpc_canvas_resolves_in_cell_and_deduplicates_alternate_content() {
    const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    const WPC_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas";

    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wpc="{WPC_NS}" xmlns:wps="{WPS_NS}">
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="0" w:type="auto"/>
                    <w:tblInd w:w="108" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2552"/><w:gridCol w:w="3402"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="460"/></w:trPr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="2552" w:type="dxa"/></w:tcPr>
                        <w:p>
                            <w:r>
                                <mc:AlternateContent>
                                    <mc:Choice Requires="wpc">
                                        <w:drawing>
                                            <wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                                                <wp:simplePos x="0" y="0"/>
                                                <wp:positionH relativeFrom="column"><wp:posOffset>234950</wp:posOffset></wp:positionH>
                                                <wp:positionV relativeFrom="paragraph"><wp:posOffset>52070</wp:posOffset></wp:positionV>
                                                <wp:extent cx="1080135" cy="207645"/>
                                                <wp:wrapNone/>
                                                <wp:docPr id="16" name="CanvasLogo"/>
                                                <a:graphic>
                                                    <a:graphicData uri="{WPC_NS}">
                                                        <wpc:wpc>
                                                            <wpc:bg><a:noFill/></wpc:bg>
                                                            <wpc:whole><a:ln><a:noFill/></a:ln></wpc:whole>
                                                            <wps:wsp>
                                                                <wps:cNvPr id="6" name="LogoPart1"/>
                                                                <wps:spPr>
                                                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="254000" cy="190500"/></a:xfrm>
                                                                    <a:custGeom>
                                                                        <a:pathLst><a:path w="100" h="100">
                                                                            <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                                                                            <a:lnTo><a:pt x="100" y="0"/></a:lnTo>
                                                                            <a:lnTo><a:pt x="50" y="100"/></a:lnTo>
                                                                            <a:close/>
                                                                        </a:path></a:pathLst>
                                                                    </a:custGeom>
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
                                    <mc:Fallback>
                                        <w:drawing>
                                            <wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                                                <wp:simplePos x="0" y="0"/>
                                                <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                                                <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                                                <wp:extent cx="127000" cy="127000"/>
                                                <wp:wrapNone/>
                                                <wp:docPr id="17" name="FallbackDuplicate"/>
                                            </wp:anchor>
                                        </w:drawing>
                                    </mc:Fallback>
                                </mc:AlternateContent>
                            </w:r>
                        </w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="3402" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t>Design Description</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
        </w:hdr>"#
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}">
            <w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdHdr"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1701" w:left="1134" w:header="708" w:footer="427" w:gutter="0"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );

    let extras = [ExtraPart {
        part_path: "word/header1.xml",
        rel_id: Some("rIdHdr"),
        rel_type: Some(REL_TYPE_HEADER),
        target: Some("header1.xml"),
        owner_part_rels: None,
        content_type: Some(CONTENT_TYPE_HEADER),
        bytes: hdr_xml.into_bytes(),
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let page = &layout.pages[0];

    // Exactly 1 anchor (AlternateContent Choice only, Fallback ignored).
    assert_eq!(page.floating_anchors.len(), 1);
    let anchor = &page.floating_anchors[0];
    let drawing = anchor.drawing.as_ref().expect("header canvas drawing");
    assert_eq!(drawing.diagram_shapes.len(), 1);
    assert_eq!(
        drawing.diagram_shapes[0].fill_color,
        Some(RgbColor::new(0x06, 0x37, 0x6C))
    );

    // Find cell (0,0)'s paragraph in laid-out header table and verify relative positioning.
    let hdr_tbl = match &page.headers[0].blocks[0] {
        BlockBox::Table(t) => t,
        _ => panic!("expected header table"),
    };
    let cell0 = &hdr_tbl.rows[0].cells[0];
    let cell_para = match &cell0.blocks[0] {
        BlockBox::Paragraph(p) => p,
        _ => panic!("expected cell paragraph"),
    };
    let expected_x0 = cell_para.content_rect.x0 + 234_950.0 / 12_700.0;
    let expected_y0 = cell_para.content_rect.y0 + 52_070.0 / 12_700.0;
    assert!(
        (drawing.rect.x0 - expected_x0).abs() < 1e-2,
        "expected x0={expected_x0}, got {}",
        drawing.rect.x0
    );
    assert!(
        (drawing.rect.y0 - expected_y0).abs() < 1e-2,
        "expected y0={expected_y0}, got {}",
        drawing.rect.y0
    );
    assert!(
        (drawing.diagram_shapes[0].rect.x0 - expected_x0).abs() < 1e-2,
        "child shape must be shifted to page coordinates"
    );
}

#[test]
fn body_alternate_content_wpg_with_pic_and_arrow_connector_places_on_page_before_break() {
    const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    const WGP_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

    let png_bytes = png_header_bytes(40, 20);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wpg="{WGP_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <mc:AlternateContent>
                            <mc:Choice Requires="wpg">
                                <w:drawing>
                                    <wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251671040" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                                        <wp:simplePos x="0" y="0"/>
                                        <wp:positionH relativeFrom="column"><wp:posOffset>280035</wp:posOffset></wp:positionH>
                                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>320675</wp:posOffset></wp:positionV>
                                        <wp:extent cx="6332220" cy="3604260"/>
                                        <wp:wrapNone/>
                                        <wp:docPr id="11" name="Group 4"/>
                                        <a:graphic>
                                            <a:graphicData uri="{WGP_NS}">
                                                <wpg:wgp>
                                                    <wpg:cNvGrpSpPr/>
                                                    <wpg:grpSpPr>
                                                        <a:xfrm>
                                                            <a:off x="0" y="0"/><a:ext cx="6332220" cy="3604260"/>
                                                            <a:chOff x="0" y="0"/><a:chExt cx="6332220" cy="3604260"/>
                                                        </a:xfrm>
                                                    </wpg:grpSpPr>
                                                    <pic:pic>
                                                        <pic:nvPicPr><pic:cNvPr id="12" name="Pic12"/><pic:cNvPicPr/></pic:nvPicPr>
                                                        <pic:blipFill><a:blip r:embed="rIdPic"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                                                        <pic:spPr>
                                                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="6332220" cy="3604260"/></a:xfrm>
                                                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                        </pic:spPr>
                                                    </pic:pic>
                                                    <wps:wsp>
                                                        <wps:cNvPr id="13" name="Connector 13"/>
                                                        <wps:spPr>
                                                            <a:xfrm><a:off x="1704975" y="1352550"/><a:ext cx="585087" cy="1144463"/></a:xfrm>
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
                            <mc:Fallback><w:r><w:t>Fallback</w:t></w:r></mc:Fallback>
                        </mc:AlternateContent>
                    </w:r>
                    <w:r><w:br w:type="page"/></w:r>
                </w:p>
                <w:p><w:r><w:t>Next Page</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1701" w:right="1134" w:bottom="1276" w:left="1134"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );

    let extras = [ExtraPart {
        part_path: "word/media/pic.png",
        rel_id: Some("rIdPic"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/pic.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png_bytes,
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages.len(), 2);
    assert_eq!(
        layout.pages[0].floating_anchors.len(),
        1,
        "anchored wpg drawing must land on page 0 before page break"
    );
    assert!(layout.pages[1].floating_anchors.is_empty());

    let drawing = layout.pages[0].floating_anchors[0]
        .drawing
        .as_ref()
        .expect("wpg drawing");
    // Expect 3 DiagramShapeBox items: <pic:pic>, connector shaft, and triangle arrowhead.
    assert_eq!(drawing.diagram_shapes.len(), 3);
    let pic_img = drawing.diagram_shapes[0]
        .image
        .as_ref()
        .expect("pic child must populate DiagramShapeImage");
    assert_eq!(pic_img.embed_rel_id.as_ref(), "rIdPic");
    assert_eq!(
        drawing.diagram_shapes[1].stroke_color,
        Some(RgbColor::new(0x43, 0x72, 0xC4))
    );
    assert_eq!(
        drawing.diagram_shapes[2].fill_color,
        Some(RgbColor::new(0x43, 0x72, 0xC4))
    );
    assert!(drawing.diagram_shapes[2].vector_path.is_some());
}

#[test]
fn shd_solid_pct_and_stripe_resolve_accurately() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:shd w:val="solid" w:color="FFFFFF" w:fill="auto"/></w:pPr>
                    <w:r><w:t>White solid</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:shd w:val="solid" w:color="auto" w:fill="000000"/></w:pPr>
                    <w:r><w:t>Black solid auto</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:shd w:val="pct25" w:color="000000" w:fill="FFFFFF"/></w:pPr>
                    <w:r><w:t>Pct25 gray</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:shd w:val="horzStripe" w:color="FF0000" w:fill="FFFF00"/></w:pPr>
                    <w:r><w:t>Stripe</w:t></w:r>
                </w:p>
                <w:sectPr>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &settings_with_mode(15), &[]);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let blocks = &layout.pages[0].columns[0].blocks;
    assert_eq!(blocks.len(), 4);

    let BlockBox::Paragraph(p0) = &blocks[0] else {
        panic!("expected para 0");
    };
    assert_eq!(p0.shadings.len(), 1);
    assert_eq!(p0.shadings[0].color, RgbColor::new(255, 255, 255));
    assert!(p0.shadings[0].pattern.is_none());

    let BlockBox::Paragraph(p1) = &blocks[1] else {
        panic!("expected para 1");
    };
    assert_eq!(p1.shadings.len(), 1);
    assert_eq!(p1.shadings[0].color, RgbColor::new(0, 0, 0));

    let BlockBox::Paragraph(p2) = &blocks[2] else {
        panic!("expected para 2");
    };
    assert_eq!(p2.shadings.len(), 1);
    assert_eq!(p2.shadings[0].color, RgbColor::new(191, 191, 191));
    assert!(p2.shadings[0].pattern.is_none());

    let BlockBox::Paragraph(p3) = &blocks[3] else {
        panic!("expected para 3");
    };
    assert_eq!(p3.shadings.len(), 1);
    assert_eq!(p3.shadings[0].color, RgbColor::new(255, 255, 0));
    let pat = p3.shadings[0].pattern.expect("expected horzStripe pattern");
    assert_eq!(pat.pattern, rocx_layout::ShadingPattern::HorzStripe);
    assert_eq!(pat.fg_color, RgbColor::new(255, 0, 0));
}

#[test]
fn page_background_parses_solid_gradient_pattern_and_ignores_unfilled() {
    let gradient_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office">
            <w:background w:color="000082">
                <v:background id="_x0000_s1025" fillcolor="silver">
                    <v:fill color2="red" angle="-135" colors="0 #000082;32768f #800040;1 #ff0000" focus="100%" type="gradientRadial"/>
                </v:background>
            </w:background>
            <w:body>
                <w:p><w:r><w:t>Bg</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg_grad = build_pkg(
        &gradient_doc,
        &default_styles(),
        &settings_with_mode(15),
        &[],
    );
    let measurer = bundled_measurer();
    let layout_grad = layout_document_full(&pkg_grad, &measurer, None, &LayoutOptions::default())
        .expect("layout grad");
    let bg = layout_grad
        .page_background
        .as_ref()
        .expect("page_background must be parsed");
    assert_eq!(bg.base_color, RgbColor::new(0x00, 0x00, 0x82));
    match bg.fill.as_ref().expect("radial gradient fill") {
        rocx_layout::VmlBackgroundFill::RadialGradient { stops, .. } => {
            assert_eq!(stops.len(), 3);
            assert!((stops[1].pos - 0.5).abs() < 0.01);
        }
        other => panic!("expected RadialGradient, got {other:?}"),
    }

    // tdf126533_noPageBitmap pattern: <w:background> without w:color and without v:background/@fillcolor => None
    let unfilled_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="{R_NS}">
            <w:background>
                <v:background id="_x0000_s1025">
                    <v:fill r:id="rIdImg" color2="black" type="frame"/>
                </v:background>
            </w:background>
            <w:body>
                <w:p><w:r><w:t>NoBg</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let pkg_unfilled = build_pkg(
        &unfilled_doc,
        &default_styles(),
        &settings_with_mode(15),
        &[],
    );
    let layout_unfilled =
        layout_document_full(&pkg_unfilled, &measurer, None, &LayoutOptions::default())
            .expect("layout unfilled");
    assert!(
        layout_unfilled.page_background.is_none(),
        "background without w:color or fillcolor must remain None"
    );
}

#[test]
fn drawing_parses_grad_fill_patt_fill_and_blip_fill_rect() {
    let png_bytes = png_header_bytes(40, 20);
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="1" name="GradShape"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                <a:gradFill>
                                                    <a:gsLst>
                                                        <a:gs pos="0"><a:srgbClr val="112233"/></a:gs>
                                                        <a:gs pos="100000"><a:srgbClr val="AABBCC"/></a:gs>
                                                    </a:gsLst>
                                                    <a:lin ang="5400000" scaled="1"/>
                                                </a:gradFill>
                                            </wps:spPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="2" name="PattShape"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                <a:pattFill prst="ltHorz">
                                                    <a:fgClr><a:srgbClr val="99FF66"/></a:fgClr>
                                                    <a:bgClr><a:srgbClr val="FFFFFF"/></a:bgClr>
                                                </a:pattFill>
                                            </wps:spPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="3" name="BlipRectShape"/>
                                <a:graphic>
                                    <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                <a:blipFill>
                                                    <a:blip r:embed="rIdPic"/>
                                                    <a:srcRect/>
                                                    <a:stretch><a:fillRect l="10000" t="-10000" r="10000" b="-10000"/></a:stretch>
                                                </a:blipFill>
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
    let extras = [ExtraPart {
        part_path: "word/media/pic.png",
        rel_id: Some("rIdPic"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/pic.png"),
        owner_part_rels: None,
        content_type: None,
        bytes: png_bytes,
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected para");
    };
    let drawings: Vec<_> = p.lines[0]
        .spacers
        .iter()
        .filter_map(|s| match &s.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .collect();
    assert_eq!(drawings.len(), 3);
    assert!(matches!(
        drawings[0].shape_fill.as_deref(),
        Some(rocx_layout::ShapeFill::LinearGradient { .. })
    ));
    assert!(matches!(
        drawings[1].shape_fill.as_deref(),
        Some(rocx_layout::ShapeFill::Pattern { .. })
    ));
    assert!(matches!(
        drawings[2].shape_fill.as_deref(),
        Some(rocx_layout::ShapeFill::Blip {
            stretch_fill_rect: Some(_),
            ..
        })
    ));
}

#[test]
fn inline_embedded_object_with_wmf_preview_resolves_as_drawing_and_falls_back_when_missing() {
    let mut wmf = Vec::new();
    wmf.extend_from_slice(&0x9AC6_CDD7_u32.to_le_bytes());
    wmf.extend_from_slice(&0_u16.to_le_bytes());
    wmf.extend_from_slice(&0_i16.to_le_bytes());
    wmf.extend_from_slice(&0_i16.to_le_bytes());
    wmf.extend_from_slice(&2880_i16.to_le_bytes()); // 2 in = 144pt
    wmf.extend_from_slice(&1440_i16.to_le_bytes()); // 1 in = 72pt
    wmf.extend_from_slice(&1440_u16.to_le_bytes());
    wmf.extend_from_slice(&0_u32.to_le_bytes());
    let mut csum = 0_u16;
    for chunk in wmf.as_chunks::<2>().0 {
        csum ^= u16::from_le_bytes(*chunk);
    }
    wmf.extend_from_slice(&csum.to_le_bytes());
    wmf.extend_from_slice(&1_u16.to_le_bytes());
    wmf.extend_from_slice(&9_u16.to_le_bytes());
    wmf.extend_from_slice(&0x0300_u16.to_le_bytes());
    wmf.extend_from_slice(&12_u32.to_le_bytes());
    wmf.extend_from_slice(&0_u16.to_le_bytes());
    wmf.extend_from_slice(&3_u32.to_le_bytes());
    wmf.extend_from_slice(&0_u16.to_le_bytes());
    wmf.extend_from_slice(&3_u32.to_le_bytes());
    wmf.extend_from_slice(&0_u16.to_le_bytes());

    let (wmf_w, wmf_h) =
        rocx_layout::probe_image_natural_size_pt(&wmf, Some("image/x-wmf")).expect("wmf probe");
    assert!((wmf_w - 144.0).abs() < 0.2, "expected 144pt, got {wmf_w}");
    assert!((wmf_h - 72.0).abs() < 0.2, "expected 72pt, got {wmf_h}");

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office">
            <w:body>
                <w:p>
                    <w:r>
                        <w:object w:dxaOrig="3856" w:dyaOrig="1081">
                            <v:shape id="Obj1" style="width:192.75pt;height:54pt"><v:imagedata r:id="rIdWmf"/></v:shape>
                            <o:OLEObject Type="Embed" ProgID="Equation.3" r:id="rIdMissingOle"/>
                        </w:object>
                        <w:object w:dxaOrig="2880" w:dyaOrig="1440">
                            <v:shape id="ObjMissing"><v:imagedata r:id="rIdNoMedia"/></v:shape>
                        </w:object>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let extras = [ExtraPart {
        part_path: "word/media/image1.wmf",
        rel_id: Some("rIdWmf"),
        rel_type: Some(REL_TYPE_IMAGE),
        target: Some("media/image1.wmf"),
        owner_part_rels: None,
        content_type: Some("image/x-wmf"),
        bytes: wmf,
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected para");
    };
    let mut drawings = Vec::new();
    let mut cards = Vec::new();
    for s in p.lines[0].spacers.iter() {
        match &s.kind {
            rocx_layout::InlineSpacerKind::InlineDrawing(Some(d)) => drawings.push(d),
            rocx_layout::InlineSpacerKind::AttachmentCard(c) => cards.push(c),
            _ => {}
        }
    }
    assert_eq!(
        drawings.len(),
        1,
        "expected WMF object preview as InlineDrawing"
    );
    assert_eq!(drawings[0].embed_rel_id.as_deref(), Some("rIdWmf"));
    assert!((drawings[0].rect.width() - 192.75).abs() < 0.2);
    assert!((drawings[0].rect.height() - 54.0).abs() < 0.2);
    assert_eq!(
        cards.len(),
        1,
        "missing image target should still fall back to AttachmentCard"
    );
}

#[test]
fn task33_group_rot_flip_grp_fill_grouped_txbx_and_connectors_layout() {
    const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}" xmlns:wpg="{WPG_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="101" name="Grp1"/>
                                <a:graphic>
                                    <a:graphicData uri="{WPG_NS}">
                                        <wpg:wgp>
                                            <wpg:cNvGrpSpPr/>
                                            <wpg:grpSpPr>
                                                <a:xfrm rot="5400000" flipH="1">
                                                    <a:off x="0" y="0"/>
                                                    <a:ext cx="1828800" cy="914400"/>
                                                    <a:chOff x="0" y="0"/>
                                                    <a:chExt cx="1828800" cy="914400"/>
                                                </a:xfrm>
                                                <a:solidFill><a:srgbClr val="112233"/></a:solidFill>
                                            </wpg:grpSpPr>
                                            <wps:wsp>
                                                <wps:cNvPr id="1" name="GrpBox"/>
                                                <wps:cNvSpPr/>
                                                <wps:spPr>
                                                    <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                                    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                    <a:grpFill/>
                                                </wps:spPr>
                                                <wps:txbx>
                                                    <w:txbxContent><w:p><w:r><w:t>Grouped Rich Box</w:t></w:r></w:p></w:txbxContent>
                                                </wps:txbx>
                                                <wps:bodyPr/>
                                            </wps:wsp>
                                            <wpg:cxnSp>
                                                <wps:cNvPr id="2" name="Cxn1"/>
                                                <wps:cNvCxnSpPr/>
                                                <wps:spPr>
                                                    <a:xfrm><a:off x="914400" y="457200"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                                    <a:prstGeom prst="bentConnector3"><a:avLst/></a:prstGeom>
                                                    <a:ln w="25400">
                                                        <a:solidFill><a:srgbClr val="CC3300"/></a:solidFill>
                                                        <a:headEnd type="triangle" w="med" len="med"/>
                                                        <a:tailEnd type="stealth" w="lg" len="lg"/>
                                                    </a:ln>
                                                </wps:spPr>
                                            </wpg:cxnSp>
                                        </wpg:wgp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="457200"/>
                                <wp:docPr id="102" name="OpenCurve"/>
                                <a:graphic>
                                    <a:graphicData uri="{WPS_NS}">
                                        <wps:wsp>
                                            <wps:cNvPr id="3" name="OpenCurve"/>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                                <a:custGeom>
                                                    <a:pathLst>
                                                        <a:path w="100" h="100" fill="none">
                                                            <a:moveTo><a:pt x="0" y="50"/></a:moveTo>
                                                            <a:arcTo wR="50" hR="50" stAng="10800000" swAng="5400000"/>
                                                            <a:lnTo><a:pt x="100" y="50"/></a:lnTo>
                                                        </a:path>
                                                    </a:pathLst>
                                                </a:custGeom>
                                                <a:ln w="19050">
                                                    <a:solidFill><a:srgbClr val="0055AA"/></a:solidFill>
                                                    <a:tailEnd type="oval" w="lg" len="lg"/>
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

    let pkg = build_pkg(&doc_xml, &default_styles(), &settings_with_mode(15), &[]);
    let layout = layout_pkg(&pkg);
    let p = page_paragraphs(&layout, 0)[0];
    let drawings: Vec<_> = p.lines[0]
        .spacers
        .iter()
        .filter_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .collect();
    assert_eq!(drawings.len(), 2);

    let grp = &drawings[0];
    assert!(
        grp.diagram_shapes.len() >= 4,
        "expected shape + connector + 2 arrowheads"
    );
    let grp_box = &grp.diagram_shapes[0];
    assert_eq!(grp_box.fill_color, Some(RgbColor::new(0x11, 0x22, 0x33)));
    let grp_extras = grp_box
        .style_extras
        .as_ref()
        .expect("grouped textbox extras");
    assert!(
        !grp_extras.composite_textbox_blocks.is_empty(),
        "grouped wps:wsp textbox must populate composite_textbox_blocks via BlockBox layout"
    );
    assert!(
        grp.diagram_shapes
            .iter()
            .any(|s| s.stroke_color == Some(RgbColor::new(0xCC, 0x33, 0x00))),
        "cxnSp connector must resolve inside group"
    );

    let open_curve = &drawings[1];
    let curve_extras = open_curve
        .style_extras
        .as_ref()
        .expect("standalone open custGeom arrow extras");
    assert_eq!(curve_extras.arrowheads.len(), 1);
}

#[test]
fn task33_wp14_size_rel_pct_pos_columns_autofit_theme_and_effects() {
    use rocx_store::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

    const WP14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
    let theme_xml = format!(
        r#"<a:theme xmlns:a="{A_NS}" name="T33">
            <a:themeElements>
                <a:clrScheme name="C33">
                    <a:dk1><a:srgbClr val="101010"/></a:dk1>
                    <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
                    <a:dk2><a:srgbClr val="303030"/></a:dk2>
                    <a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
                    <a:accent1><a:srgbClr val="2E75B6"/></a:accent1>
                    <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                    <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                    <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                    <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                    <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                    <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                    <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                </a:clrScheme>
                <a:fontScheme name="F33">
                    <a:majorFont><a:latin typeface="Calibri"/></a:majorFont>
                    <a:minorFont><a:latin typeface="Calibri"/></a:minorFont>
                </a:fontScheme>
                <a:fmtScheme name="Fmt33">
                    <a:fillStyleLst>
                        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
                    </a:fillStyleLst>
                    <a:lnStyleLst>
                        <a:ln w="25400" cap="rnd"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="dash"/></a:ln>
                    </a:lnStyleLst>
                    <a:effectStyleLst>
                        <a:effectStyle>
                            <a:effectLst>
                                <a:outerShdw blurRad="38100" dist="25400" dir="2700000">
                                    <a:schemeClr val="phClr"><a:alpha val="50000"/></a:schemeClr>
                                </a:outerShdw>
                            </a:effectLst>
                        </a:effectStyle>
                    </a:effectStyleLst>
                    <a:bgFillStyleLst>
                        <a:solidFill><a:schemeClr val="phClr"/></a:solidFill>
                    </a:bgFillStyleLst>
                </a:fmtScheme>
            </a:themeElements>
        </a:theme>"#
    );

    let col_paras: String = (1..=20)
        .map(|i| format!(r#"<w:p><w:r><w:t>Col Item {i}</w:t></w:r></w:p>"#))
        .collect();
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:wp14="{WP14_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                                <wp:positionH relativeFrom="margin"><wp14:pctPosHOffset>20000</wp14:pctPosHOffset></wp:positionH>
                                <wp:positionV relativeFrom="margin"><wp14:pctPosVOffset>10000</wp14:pctPosVOffset></wp:positionV>
                                <wp:extent cx="914400" cy="914400"/>
                                <wp14:sizeRelH relativeFrom="margin"><wp14:pctWidth>50000</wp14:pctWidth></wp14:sizeRelH>
                                <wp14:sizeRelV relativeFrom="margin"><wp14:pctHeight>25000</wp14:pctHeight></wp14:sizeRelV>
                                <wp:wrapNone/>
                                <wp:docPr id="201" name="RelAnchor"/>
                                <a:graphic>
                                    <a:graphicData uri="{WPS_NS}">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                                <a:scene3d>
                                                    <a:camera prst="orthographicFront"/>
                                                    <a:lightRig rig="threePt" dir="t"/>
                                                </a:scene3d>
                                                <a:sp3d extrusionH="50800"><a:bevelT w="25400" h="25400" prst="circle"/></a:sp3d>
                                            </wps:spPr>
                                            <wps:style>
                                                <a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef>
                                                <a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>
                                                <a:effectRef idx="1"><a:schemeClr val="dk1"/></a:effectRef>
                                            </wps:style>
                                            <wps:txbx>
                                                <w:txbxContent>
                                                    {col_paras}
                                                </w:txbxContent>
                                            </wps:txbx>
                                            <wps:bodyPr numCol="2" spcCol="144000">
                                                <a:normAutofit fontScale="80000" lnSpcReduction="20000"/>
                                            </wps:bodyPr>
                                        </wps:wsp>
                                    </a:graphicData>
                                </a:graphic>
                            </wp:anchor>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="127000"/>
                                <wp:docPr id="202" name="AutoFitBox"/>
                                <a:graphic>
                                    <a:graphicData uri="{WPS_NS}">
                                        <wps:wsp>
                                            <wps:spPr>
                                                <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="127000"/></a:xfrm>
                                                <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                            </wps:spPr>
                                            <wps:txbx>
                                                <w:txbxContent>
                                                    <w:p><w:r><w:t>AutoFit Line One</w:t></w:r></w:p>
                                                    <w:p><w:r><w:t>AutoFit Line Two</w:t></w:r></w:p>
                                                    <w:p><w:r><w:t>AutoFit Line Three</w:t></w:r></w:p>
                                                </w:txbxContent>
                                            </wps:txbx>
                                            <wps:bodyPr><a:spAutoFit/></wps:bodyPr>
                                        </wps:wsp>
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

    let extras = [ExtraPart {
        part_path: "word/theme/theme1.xml",
        rel_id: Some("rIdTheme"),
        rel_type: Some(REL_TYPE_THEME),
        target: Some("theme/theme1.xml"),
        owner_part_rels: None,
        content_type: Some(CONTENT_TYPE_THEME),
        bytes: theme_xml.into_bytes(),
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let layout = layout_pkg(&pkg);
    let page = &layout.pages[0];

    // Page 612x792 with 72pt margins -> margin box 468x648 starting at (72, 72).
    assert_eq!(page.floating_anchors.len(), 1);
    let anchor_db = page.floating_anchors[0]
        .drawing
        .as_ref()
        .expect("rel anchor");
    assert!((anchor_db.rect.x0 - (72.0 + 468.0 * 0.2)).abs() < 0.5);
    assert!((anchor_db.rect.y0 - (72.0 + 648.0 * 0.1)).abs() < 0.5);
    assert!((anchor_db.rect.width() - 468.0 * 0.5).abs() < 0.5);
    assert!((anchor_db.rect.height() - 648.0 * 0.25).abs() < 0.5);

    // Theme fmtScheme styling + 3D + effects + 2-column textbox + normAutofit fontScale.
    assert_eq!(anchor_db.fill_color, Some(RgbColor::new(0x2E, 0x75, 0xB6)));
    assert_eq!(
        anchor_db.stroke_color,
        Some(RgbColor::new(0x2E, 0x75, 0xB6))
    );
    assert!((anchor_db.stroke_width_pt - 2.0).abs() < 0.1);
    let fx = anchor_db
        .style_extras
        .as_ref()
        .and_then(|e| e.effects)
        .expect("theme+3d effects");
    assert!(fx.outer_shadow.is_some() && fx.scene_3d.is_some() && fx.props_3d.is_some());
    assert!(anchor_db.textbox_blocks.len() >= 2);
    let b0_x = anchor_db.textbox_blocks[0].rect().x0;
    let last_x = anchor_db
        .textbox_blocks
        .last()
        .expect("col2 block")
        .rect()
        .x0;
    assert!(
        last_x > b0_x + 20.0,
        "expected numCol=2 column offset: b0_x={b0_x}, last_x={last_x}"
    );
    let BlockBox::Paragraph(p0) = &anchor_db.textbox_blocks[0] else {
        panic!("expected paragraph in col1");
    };
    assert!(
        p0.lines[0].runs[0].font_size_pt < 10.0,
        "expected 80% normAutofit fontScale"
    );

    // Inline spAutoFit shape expands beyond initial 10pt height with zero overflow.
    let p = page_paragraphs(&layout, 0)[0];
    let inline_db = p.lines[0]
        .spacers
        .iter()
        .find_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .expect("autofit inline drawing");
    assert!(
        inline_db.rect.height() > 20.0,
        "spAutoFit should expand height: {}",
        inline_db.rect.height()
    );
    assert!(!inline_db.has_overflow);
}

#[test]
fn fix_round1_lnref_omitted_fill_multicolumn_dml_txbody_rot_group_multisubpath_and_wp14() {
    use rocx_contracts::ShapeStrokeDash;
    use rocx_layout::TextOutlineDash;
    use rocx_store::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

    const WPG_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup";
    const WP14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";

    let theme_xml = format!(
        r#"<a:theme xmlns:a="{A_NS}" name="TFix1">
            <a:themeElements>
                <a:clrScheme name="CFix1">
                    <a:dk1><a:srgbClr val="111111"/></a:dk1>
                    <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
                    <a:dk2><a:srgbClr val="222222"/></a:dk2>
                    <a:lt2><a:srgbClr val="EEEEEE"/></a:lt2>
                    <a:accent1><a:srgbClr val="1F6FEB"/></a:accent1>
                    <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
                    <a:accent3><a:srgbClr val="A5A5A5"/></a:accent3>
                    <a:accent4><a:srgbClr val="FFC000"/></a:accent4>
                    <a:accent5><a:srgbClr val="5B9BD5"/></a:accent5>
                    <a:accent6><a:srgbClr val="70AD47"/></a:accent6>
                    <a:hlink><a:srgbClr val="0563C1"/></a:hlink>
                    <a:folHlink><a:srgbClr val="954F72"/></a:folHlink>
                </a:clrScheme>
                <a:fontScheme name="FFix1"><a:majorFont><a:latin typeface="Calibri"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme>
                <a:fmtScheme name="FmtFix1">
                    <a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>
                    <a:lnStyleLst><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>
                    <a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>
                    <a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst>
                </a:fmtScheme>
            </a:themeElements>
        </a:theme>"#
    );

    let dml_col_paras: String = (1..=4)
        .map(|i| format!(r#"<a:p><a:r><a:rPr sz="1100"/><a:t>Dml Col {i}</a:t></a:r></a:p>"#))
        .collect();
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:wp14="{WP14_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}" xmlns:wpg="{WPG_NS}">
            <w:body>
                <w:p>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="457200"/>
                                <wp:docPr id="301" name="LnRefDashOnly"/>
                                <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                        <a:ln w="38100"><a:prstDash val="dot"/></a:ln>
                                    </wps:spPr>
                                    <wps:style><a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef></wps:style>
                                </wps:wsp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="914400" cy="457200"/>
                                <wp:docPr id="302" name="LnRefNoFill"/>
                                <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                        <a:ln w="38100"><a:noFill/></a:ln>
                                    </wps:spPr>
                                    <wps:style><a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef></wps:style>
                                </wps:wsp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="127000"/>
                                <wp:docPr id="303" name="WmlTwoColAutofit"/>
                                <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="127000"/></a:xfrm>
                                        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                    </wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p><w:r><w:t>WML C1 A</w:t></w:r></w:p>
                                        <w:p><w:r><w:t>WML C1 B</w:t></w:r></w:p>
                                        <w:p><w:r><w:t>WML C2 A</w:t></w:r></w:p>
                                        <w:p><w:r><w:t>WML C2 B</w:t></w:r></w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr numCol="2" spcCol="144000"><a:spAutoFit/></wps:bodyPr>
                                </wps:wsp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1828800" cy="914400"/>
                                <wp:docPr id="304" name="RotatedGroupDmlTxBody"/>
                                <a:graphic><a:graphicData uri="{WPG_NS}"><wpg:wgp>
                                    <wpg:cNvGrpSpPr/>
                                    <wpg:grpSpPr>
                                        <a:xfrm rot="5400000">
                                            <a:off x="0" y="0"/><a:ext cx="1828800" cy="914400"/>
                                            <a:chOff x="0" y="0"/><a:chExt cx="1828800" cy="914400"/>
                                        </a:xfrm>
                                    </wpg:grpSpPr>
                                    <wps:wsp>
                                        <wps:cNvPr id="401" name="RotDmlBox"/>
                                        <wps:spPr>
                                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm>
                                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                            <a:solidFill><a:srgbClr val="DDEEFF"/></a:solidFill>
                                        </wps:spPr>
                                        <wps:txBody>
                                            <a:bodyPr numCol="2" spcCol="144000"><a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp></a:bodyPr>
                                            {dml_col_paras}
                                        </wps:txBody>
                                    </wps:wsp>
                                    <wps:wsp>
                                        <wps:cNvPr id="402" name="RotWmlQueryBox"/>
                                        <wps:spPr>
                                            <a:xfrm><a:off x="0" y="457200"/><a:ext cx="1828800" cy="457200"/></a:xfrm>
                                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                                        </wps:spPr>
                                        <wps:txbx><w:txbxContent><w:p><w:r><w:t>Indexed Grouped Para</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                                        <wps:bodyPr/>
                                    </wps:wsp>
                                </wpg:wgp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:inline distT="0" distB="0" distL="0" distR="0">
                                <wp:extent cx="1371600" cy="914400"/>
                                <wp:docPr id="305" name="MultiSubpathArrow"/>
                                <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp>
                                    <wps:spPr>
                                        <a:xfrm><a:off x="0" y="0"/><a:ext cx="1371600" cy="914400"/></a:xfrm>
                                        <a:custGeom>
                                            <a:pathLst>
                                                <a:path w="100" h="100" fill="norm" stroke="0">
                                                    <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                                                    <a:lnTo><a:pt x="40" y="0"/></a:lnTo>
                                                    <a:lnTo><a:pt x="40" y="40"/></a:lnTo>
                                                    <a:lnTo><a:pt x="0" y="40"/></a:lnTo>
                                                    <a:close/>
                                                </a:path>
                                                <a:path w="100" h="100" fill="none">
                                                    <a:moveTo><a:pt x="10" y="75"/></a:moveTo>
                                                    <a:lnTo><a:pt x="90" y="75"/></a:lnTo>
                                                </a:path>
                                            </a:pathLst>
                                        </a:custGeom>
                                        <a:solidFill><a:srgbClr val="336699"/></a:solidFill>
                                        <a:ln w="25400"><a:solidFill><a:srgbClr val="CC0000"/></a:solidFill><a:tailEnd type="triangle" w="med" len="med"/></a:ln>
                                    </wps:spPr>
                                </wps:wsp></a:graphicData></a:graphic>
                            </wp:inline>
                        </w:drawing>
                    </w:r>
                    <w:r>
                        <w:drawing>
                            <wp:anchor behindDoc="0" allowOverlap="1" distT="0" distB="0" distL="0" distR="0">
                                <wp:positionH relativeFrom="margin"><wp:posOffset>0</wp:posOffset></wp:positionH>
                                <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                                <wp:extent cx="457200" cy="457200"/>
                                <wp14:sizeRelH relativeFrom="margin"><wp14:pctWidth>50000</wp14:pctWidth></wp14:sizeRelH>
                                <wp14:sizeRelV relativeFrom="margin"><wp14:pctHeight>10000</wp14:pctHeight></wp14:sizeRelV>
                                <wp:wrapNone/>
                                <wp:docPr id="306" name="Wp14PreResizeText"/>
                                <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent><w:p><w:r><w:t>Fits cleanly on one line inside 234pt.</w:t></w:r></w:p></w:txbxContent></wps:txbx>
                                    <wps:bodyPr/>
                                </wps:wsp></a:graphicData></a:graphic>
                            </wp:anchor>
                        </w:drawing>
                    </w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );

    let extras = [ExtraPart {
        part_path: "word/theme/theme1.xml",
        rel_id: Some("rIdTheme"),
        rel_type: Some(REL_TYPE_THEME),
        target: Some("theme/theme1.xml"),
        owner_part_rels: None,
        content_type: Some(CONTENT_TYPE_THEME),
        bytes: theme_xml.into_bytes(),
    }];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let layout = layout_pkg(&pkg);
    let p = page_paragraphs(&layout, 0)[0];
    let inlines: Vec<_> = p
        .lines
        .iter()
        .flat_map(|l| l.spacers.iter())
        .filter_map(|s| match &s.kind {
            InlineSpacerKind::InlineDrawing(Some(d)) => Some(d),
            _ => None,
        })
        .collect();
    assert_eq!(inlines.len(), 5);

    // Important #1: <a:ln w="38100"><a:prstDash val="dot"/></a:ln> inherits lnRef color.
    let db_ln_ref = &inlines[0];
    assert_eq!(
        db_ln_ref.stroke_color,
        Some(RgbColor::new(0x1F, 0x6F, 0xEB))
    );
    assert_eq!(db_ln_ref.stroke_dash, ShapeStrokeDash::Dot);
    assert!((db_ln_ref.stroke_width_pt - 3.0).abs() < 0.05);
    assert_ne!(
        db_ln_ref
            .style_extras
            .as_ref()
            .and_then(|e| e.stroke_prst_dash),
        Some(TextOutlineDash::LgDash)
    );

    // Important #1b: explicit <a:noFill/> clears stroke even when lnRef exists.
    let db_no_fill = &inlines[1];
    assert_eq!(db_no_fill.stroke_color, None);
    assert_eq!(db_no_fill.stroke_width_pt, 0.0);

    // Important #2: WML 2-col spAutoFit uses max column height (~24-30pt), NOT sum across 4 rows (>48pt).
    let db_two_col = &inlines[2];
    assert!(!db_two_col.has_overflow);
    assert!(
        db_two_col.rect.height() < 42.0,
        "2-col spAutoFit height should reflect max column height, got {}",
        db_two_col.rect.height()
    );
    assert!(db_two_col.textbox_blocks.len() == 4);
    assert!(db_two_col.textbox_blocks[2].rect().x0 > db_two_col.textbox_blocks[0].rect().x0 + 40.0);

    assert_fix_round1_group_and_multi(&layout, &inlines);
}

fn assert_fix_round1_group_and_multi(
    layout: &rocx_layout::DocumentLayout,
    inlines: &[&std::sync::Arc<rocx_layout::DrawingBox>],
) {
    use kurbo::Shape as _;
    use rocx_layout::ShapePathFillMode;
    // Important #3 & #4 & Minor #7: Rotated group with DML <txBody numCol=2> + WML grouped box in local coords + transform + query index.
    let db_grp = &inlines[3];
    let dml_shape = &db_grp.diagram_shapes[0];
    let dml_ex = dml_shape
        .style_extras
        .as_ref()
        .expect("dml composite extras");
    assert!(!dml_ex.composite_textbox_blocks.is_empty());
    let dml_local = dml_ex.composite_textbox_rect.expect("local unrotated rect");
    assert!(dml_local.width() > 100.0);
    assert!(
        dml_local.height() < 50.0,
        "expected unrotated 144x36pt local rect, got {dml_local:?}"
    );
    assert!(dml_ex.composite_textbox_transform.is_some());
    assert!(
        dml_ex.composite_textbox_blocks.last().unwrap().rect().x0
            > dml_ex.composite_textbox_blocks[0].rect().x0 + 40.0,
        "grouped DML txBody numCol=2 should span columns"
    );
    let wml_grouped_shape = &db_grp.diagram_shapes[1];
    let wml_ex = wml_grouped_shape
        .style_extras
        .as_ref()
        .expect("wml grouped extras");
    if let BlockBox::Paragraph(gp) = &wml_ex.composite_textbox_blocks[0] {
        assert_eq!(layout.page_indices_for_paragraph(gp.paragraph_id), &[0]);
    } else {
        panic!("expected grouped paragraph");
    }

    // Important #5: Multi-subpath custGeom preserves subpath[0] closed body while trimming only subpath[1] open line.
    let db_multi = &inlines[4];
    let multi_ex = db_multi
        .style_extras
        .as_ref()
        .expect("multi subpath extras");
    assert_eq!(multi_ex.subpaths.len(), 2);
    assert_eq!(multi_ex.subpaths[0].fill_mode, ShapePathFillMode::Norm);
    assert!(!multi_ex.subpaths[0].stroke);
    let sub0_bb = multi_ex.subpaths[0].path.bounding_box();
    let sub1_bb = multi_ex.subpaths[1].path.bounding_box();
    assert!(
        (sub0_bb.y1 - db_multi.rect.y0) < 35.0,
        "subpath[0] y1 intact: {sub0_bb:?}"
    );
    assert!(
        (sub0_bb.x1 - db_multi.rect.x0) < 50.0,
        "subpath[0] x1 intact: {sub0_bb:?}"
    );
    assert!(
        (sub1_bb.y0 - db_multi.rect.y0) > 50.0,
        "subpath[1] y0 at 75%: {sub1_bb:?}"
    );
    assert!(
        (sub1_bb.x1 - db_multi.rect.x0) < 97.0,
        "subpath[1] shortened for tailEnd: {sub1_bb:?}"
    );
    assert!(multi_ex.subpaths[1].stroke);
    assert_eq!(multi_ex.arrowheads.len(), 1);

    // Important #7: wp14:sizeRelH (50% of 468pt margin = 234pt) applies BEFORE textbox wrapping -> text fits on 1 line!
    let anchor_db = layout.pages[0].floating_anchors[0]
        .drawing
        .as_ref()
        .expect("wp14 anchor");
    assert!((anchor_db.rect.width() - 234.0).abs() < 0.5);
    if let BlockBox::Paragraph(ap) = &anchor_db.textbox_blocks[0] {
        assert_eq!(
            ap.lines.len(),
            1,
            "wp14:sizeRelH 234pt width should resolve before text wrapping so sentence fits on 1 line (got {} lines)",
            ap.lines.len()
        );
    } else {
        panic!("expected anchor paragraph");
    }
}

fn find_first_drawing_id(pkg: &OoxmlPackage) -> rocx_contracts::NodeId {
    let main_part = pkg.main_part();
    let mut stack = vec![&main_part.root];
    while let Some(el) = stack.pop() {
        if el.kind == rocx_store::NodeKind::Drawing {
            return el.id;
        }
        for c in el.children.iter().rev() {
            if let Some(ce) = c.as_element() {
                stack.push(ce);
            }
        }
    }
    panic!("expected <w:drawing> node");
}

#[test]
fn smartart_direct_drawing_xml_renders_groups_txxfrm_images_and_scaling() {
    use rocx_contracts::PartId;
    use rocx_layout::ShapeFill;
    use rocx_store::{
        CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING, DGM_NS, DSP_NS,
        REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING,
    };

    let png_1x1: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let data_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}" xmlns:dsp="{DSP_NS}">
            <dgm:ptLst>
                <dgm:pt modelId="{{DOC}}" type="doc"><dgm:prSet loCatId="process"/></dgm:pt>
                <dgm:pt modelId="{{N1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Node One</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{N2}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Grouped Two</a:t></a:r></a:p></dgm:t></dgm:pt>
            </dgm:ptLst>
            <dgm:cxnLst>
                <dgm:cxn modelId="{{C1}}" type="parOf" srcId="{{DOC}}" destId="{{N1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C2}}" type="parOf" srcId="{{DOC}}" destId="{{N2}}" srcOrd="1"/>
            </dgm:cxnLst>
            <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId="rIdDrw"/></dgm:ext></dgm:extLst>
        </dgm:dataModel>"#
    );

    // spTree natural coordinate space is 5_080_000 x 2_540_000 (400 x 200 pt),
    // while Word <wp:extent> is 2_540_000 x 1_270_000 (200 x 100 pt) => exact 0.5x scaling!
    let drawing_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}" xmlns:pic="{PIC_NS}">
            <dsp:spTree>
                <dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                <dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="5080000" cy="2540000"/><a:chOff x="0" y="0"/><a:chExt cx="5080000" cy="2540000"/></a:xfrm></dsp:grpSpPr>
                <dsp:sp modelId="{{N1}}">
                    <dsp:nvSpPr><dsp:cNvPr id="1" name="Node1"/><dsp:cNvSpPr/></dsp:nvSpPr>
                    <dsp:spPr>
                        <a:xfrm><a:off x="127000" y="254000"/><a:ext cx="1905000" cy="1270000"/></a:xfrm>
                        <a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>
                        <a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="1D4ED8"/></a:gs><a:gs pos="100000"><a:srgbClr val="3B82F6"/></a:gs></a:gsLst><a:lin ang="0"/></a:gradFill>
                        <a:ln w="12700"><a:solidFill><a:srgbClr val="1E3A8A"/></a:solidFill></a:ln>
                    </dsp:spPr>
                    <dsp:style><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style>
                    <dsp:txBody>
                        <a:bodyPr anchor="ctr"/>
                        <a:lstStyle/>
                        <a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="1400"/><a:t>Node One</a:t></a:r></a:p>
                    </dsp:txBody>
                    <dsp:txXfrm rot="5400000"><a:off x="127000" y="254000"/><a:ext cx="1905000" cy="1270000"/></dsp:txXfrm>
                </dsp:sp>
                <dsp:cxnSp>
                    <dsp:nvCxnSpPr><dsp:cNvPr id="2" name="Arrow"/><dsp:cNvCxnSpPr/></dsp:nvCxnSpPr>
                    <dsp:spPr>
                        <a:xfrm><a:off x="2032000" y="889000"/><a:ext cx="635000" cy="0"/></a:xfrm>
                        <a:prstGeom prst="line"><a:avLst/></a:prstGeom>
                        <a:ln w="19050"><a:solidFill><a:srgbClr val="111827"/></a:solidFill><a:tailEnd type="triangle" w="med" len="med"/></a:ln>
                    </dsp:spPr>
                </dsp:cxnSp>
                <dsp:grpSp>
                    <dsp:nvGrpSpPr><dsp:cNvPr id="3" name="Grp"/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                    <dsp:grpSpPr><a:xfrm><a:off x="2667000" y="254000"/><a:ext cx="2286000" cy="2032000"/><a:chOff x="0" y="0"/><a:chExt cx="2286000" cy="2032000"/></a:xfrm></dsp:grpSpPr>
                    <dsp:sp modelId="{{N2}}">
                        <dsp:nvSpPr><dsp:cNvPr id="4" name="Node2"/><dsp:cNvSpPr/></dsp:nvSpPr>
                        <dsp:spPr>
                            <a:xfrm><a:off x="0" y="0"/><a:ext cx="2286000" cy="1016000"/></a:xfrm>
                            <a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom>
                            <a:solidFill><a:srgbClr val="10B981"/></a:solidFill>
                        </dsp:spPr>
                        <dsp:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr sz="1100"/><a:t>Grouped Two</a:t></a:r></a:p></dsp:txBody>
                    </dsp:sp>
                    <pic:pic>
                        <pic:nvPicPr><pic:cNvPr id="5" name="NodeIcon"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip r:embed="rIdNodeImg"/></pic:blipFill>
                        <pic:spPr>
                            <a:xfrm><a:off x="0" y="1143000"/><a:ext cx="635000" cy="635000"/></a:xfrm>
                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                        </pic:spPr>
                    </pic:pic>
                    <dsp:sp>
                        <dsp:nvSpPr><dsp:cNvPr id="6" name="BlipCard"/><dsp:cNvSpPr/></dsp:nvSpPr>
                        <dsp:spPr>
                            <a:xfrm><a:off x="762000" y="1143000"/><a:ext cx="635000" cy="635000"/></a:xfrm>
                            <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
                            <a:blipFill><a:blip r:embed="rIdNodeImg"/></a:blipFill>
                        </dsp:spPr>
                    </dsp:sp>
                </dsp:grpSp>
            </dsp:spTree>
        </dsp:drawing>"#
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:dgm="{DGM_NS}">
            <w:body>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="2540000" cy="1270000"/>
                    <wp:docPr id="88" name="RichSmartArt"/>
                    <a:graphic><a:graphicData uri="{DGM_NS}">
                        <dgm:relIds r:dm="rIdDm"/>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );

    let extras = [
        ExtraPart {
            part_path: "word/diagrams/data1.xml",
            rel_id: Some("rIdDm"),
            rel_type: Some(REL_TYPE_DIAGRAM_DATA),
            target: Some("diagrams/data1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DATA),
            bytes: data_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/drawing1.xml",
            rel_id: Some("rIdDrw"),
            rel_type: Some(REL_TYPE_DIAGRAM_DRAWING),
            target: Some("drawing1.xml"),
            owner_part_rels: Some("word/diagrams/_rels/data1.xml.rels"),
            content_type: Some(CONTENT_TYPE_DIAGRAM_DRAWING),
            bytes: drawing_xml.clone().into_bytes(),
        },
        ExtraPart {
            part_path: "word/media/node_icon.png",
            rel_id: Some("rIdNodeImg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("../media/node_icon.png"),
            owner_part_rels: Some("word/diagrams/_rels/drawing1.xml.rels"),
            content_type: None,
            bytes: png_1x1.clone(),
        },
    ];
    let pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras,
    );
    let did = find_first_drawing_id(&pkg);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let db = find_inline_drawing_box(&layout, did);
    assert!((db.rect.width() - 200.0).abs() < 0.5);
    assert!((db.rect.height() - 100.0).abs() < 0.5);
    // Node1 + ArrowShaft + ArrowHead + Grouped Node2 + pic:pic + BlipCard = 6 shapes.
    assert_eq!(
        db.diagram_shapes.len(),
        6,
        "shapes: {:?}",
        db.diagram_shapes.len()
    );

    let drawing1_id = PartId::new("word/diagrams/drawing1.xml").unwrap();
    // Shape 0: scaled by 0.5x into 200x100pt box, rotated txXfrm, gradFill, lt1 style fontRef.
    let s0 = &db.diagram_shapes[0];
    let s0_local_x = s0.rect.x0 - db.rect.x0;
    assert!((s0_local_x - 5.0).abs() < 0.5, "scaled x0={s0_local_x}");
    assert!(
        (s0.rect.width() - 75.0).abs() < 0.5,
        "scaled w={}",
        s0.rect.width()
    );
    assert!(matches!(
        s0.shape_fill.as_deref(),
        Some(ShapeFill::LinearGradient { .. })
    ));
    let s0_ex = s0.style_extras.as_ref().expect("txBody extras");
    assert!(!s0_ex.composite_textbox_blocks.is_empty());
    assert!(s0_ex.composite_textbox_transform.is_some());

    // Shape 1 & 2: connector shaft + filled triangle arrowhead.
    assert!(db.diagram_shapes[1].stroke_color.is_some());
    assert!(db.diagram_shapes[2].fill_color.is_some());
    assert!(db.diagram_shapes[2].vector_path.is_some());

    // Shape 4: pic:pic image resolves against word/diagrams/drawing1.xml!
    let pic_img = db.diagram_shapes[4].image.as_ref().expect("pic image");
    assert_eq!(pic_img.embed_rel_id.as_ref(), "rIdNodeImg");
    assert_eq!(pic_img.source_part_id.as_ref(), Some(&drawing1_id));

    // Shape 5: dsp:sp blipFill also resolves against word/diagrams/drawing1.xml!
    assert!(matches!(
        db.diagram_shapes[5].shape_fill.as_deref(),
        Some(ShapeFill::Blip { part_id, rel_id, .. })
            if *part_id == drawing1_id && rel_id.as_ref() == "rIdNodeImg"
    ));

    // Verify sibling document.xml.rels lookup (without dataModelExt or data1.xml.rels) also finds drawing1.xml.
    let data_no_ext = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}">
            <dgm:ptLst>
                <dgm:pt modelId="{{DOC}}" type="doc"><dgm:prSet loCatId="process"/></dgm:pt>
                <dgm:pt modelId="{{N1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Node One</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{N2}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Grouped Two</a:t></a:r></a:p></dgm:t></dgm:pt>
            </dgm:ptLst>
            <dgm:cxnLst>
                <dgm:cxn modelId="{{C1}}" type="parOf" srcId="{{DOC}}" destId="{{N1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C2}}" type="parOf" srcId="{{DOC}}" destId="{{N2}}" srcOrd="1"/>
            </dgm:cxnLst>
        </dgm:dataModel>"#
    );
    let sibling_extras = [
        ExtraPart {
            part_path: "word/diagrams/data1.xml",
            rel_id: Some("rIdDm"),
            rel_type: Some(REL_TYPE_DIAGRAM_DATA),
            target: Some("diagrams/data1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DATA),
            bytes: data_no_ext.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/drawing1.xml",
            rel_id: Some("rIdDrwOwner"),
            rel_type: Some(REL_TYPE_DIAGRAM_DRAWING),
            target: Some("diagrams/drawing1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DRAWING),
            bytes: drawing_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/media/node_icon.png",
            rel_id: Some("rIdNodeImg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("../media/node_icon.png"),
            owner_part_rels: Some("word/diagrams/_rels/drawing1.xml.rels"),
            content_type: None,
            bytes: png_1x1,
        },
    ];
    let sibling_pkg = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &sibling_extras,
    );
    let sib_did = find_first_drawing_id(&sibling_pkg);
    let sib_layout = layout_document_full(&sibling_pkg, &measurer, None, &LayoutOptions::default())
        .expect("sibling layout");
    let sib_db = find_inline_drawing_box(&sib_layout, sib_did);
    assert_eq!(sib_db.diagram_shapes.len(), 6);
}

#[test]
fn smartart_stale_or_invalidated_drawing_xml_falls_back_to_synthesis() {
    use rocx_store::{
        CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING, DGM_NS, DSP_NS,
        REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:dgm="{DGM_NS}">
            <w:body>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="3657600" cy="2286000"/>
                    <wp:docPr id="9" name="StaleSmartArt"/>
                    <a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rIdDm"/></a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let stale_drawing_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="{A_NS}">
            <dsp:spTree>
                <dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                <dsp:grpSpPr/>
                <dsp:sp><dsp:nvSpPr><dsp:cNvPr id="1" name="S1"/><dsp:cNvSpPr/></dsp:nvSpPr>
                    <dsp:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="1143000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="CCCCCC"/></a:solidFill></dsp:spPr>
                    <dsp:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Stale Old Label</a:t></a:r></a:p></dsp:txBody>
                </dsp:sp>
            </dsp:spTree>
        </dsp:drawing>"#
    );
    let fresh_data_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}" xmlns:dsp="{DSP_NS}">
            <dgm:ptLst>
                <dgm:pt modelId="{{DOC}}" type="doc"><dgm:prSet loCatId="process"/></dgm:pt>
                <dgm:pt modelId="{{N1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Fresh Edited</a:t></a:r></a:p></dgm:t></dgm:pt>
                <dgm:pt modelId="{{N2}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Step Two</a:t></a:r></a:p></dgm:t></dgm:pt>
            </dgm:ptLst>
            <dgm:cxnLst>
                <dgm:cxn modelId="{{C1}}" type="parOf" srcId="{{DOC}}" destId="{{N1}}" srcOrd="0"/>
                <dgm:cxn modelId="{{C2}}" type="parOf" srcId="{{DOC}}" destId="{{N2}}" srcOrd="1"/>
            </dgm:cxnLst>
            <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId="rIdDrw"/></dgm:ext></dgm:extLst>
        </dgm:dataModel>"#
    );

    let extras_stale = [
        ExtraPart {
            part_path: "word/diagrams/data1.xml",
            rel_id: Some("rIdDm"),
            rel_type: Some(REL_TYPE_DIAGRAM_DATA),
            target: Some("diagrams/data1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DATA),
            bytes: fresh_data_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/drawing1.xml",
            rel_id: Some("rIdDrw"),
            rel_type: Some(REL_TYPE_DIAGRAM_DRAWING),
            target: Some("drawing1.xml"),
            owner_part_rels: Some("word/diagrams/_rels/data1.xml.rels"),
            content_type: Some(CONTENT_TYPE_DIAGRAM_DRAWING),
            bytes: stale_drawing_xml.clone().into_bytes(),
        },
    ];
    let pkg_stale = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras_stale,
    );
    let did = find_first_drawing_id(&pkg_stale);
    let measurer = bundled_measurer();
    let layout =
        layout_document_full(&pkg_stale, &measurer, None, &LayoutOptions::default()).expect("lay");
    let db = find_inline_drawing_box(&layout, did);
    let synth_texts: String = db
        .diagram_shapes
        .iter()
        .flat_map(|s| s.runs.iter())
        .filter_map(|r| {
            r.extras
                .as_deref()
                .and_then(|e| e.synthetic_text.as_deref())
                .map(String::as_str)
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        synth_texts.contains("Fresh") && synth_texts.contains("Step"),
        "expected fallback synthesis runs with fresh data*.xml text, got: {synth_texts:?}"
    );
    assert!(!synth_texts.contains("Stale Old Label"));

    // Invalidated relId="" also triggers deterministic fallback even if labels happened to match.
    let inv_data_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{A_NS}" xmlns:dsp="{DSP_NS}">
            <dgm:ptLst>
                <dgm:pt modelId="{{DOC}}" type="doc"><dgm:prSet loCatId="list"/></dgm:pt>
                <dgm:pt modelId="{{N1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Stale Old Label</a:t></a:r></a:p></dgm:t></dgm:pt>
            </dgm:ptLst>
            <dgm:cxnLst><dgm:cxn modelId="{{C1}}" type="parOf" srcId="{{DOC}}" destId="{{N1}}" srcOrd="0"/></dgm:cxnLst>
            <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId=""/></dgm:ext></dgm:extLst>
        </dgm:dataModel>"#
    );
    let extras_inv = [
        ExtraPart {
            part_path: "word/diagrams/data1.xml",
            rel_id: Some("rIdDm"),
            rel_type: Some(REL_TYPE_DIAGRAM_DATA),
            target: Some("diagrams/data1.xml"),
            owner_part_rels: None,
            content_type: Some(CONTENT_TYPE_DIAGRAM_DATA),
            bytes: inv_data_xml.into_bytes(),
        },
        ExtraPart {
            part_path: "word/diagrams/drawing1.xml",
            rel_id: Some("rIdDrw"),
            rel_type: Some(REL_TYPE_DIAGRAM_DRAWING),
            target: Some("drawing1.xml"),
            owner_part_rels: Some("word/diagrams/_rels/data1.xml.rels"),
            content_type: Some(CONTENT_TYPE_DIAGRAM_DRAWING),
            bytes: stale_drawing_xml.into_bytes(),
        },
    ];
    let pkg_inv = build_pkg(
        &doc_xml,
        &default_styles(),
        &settings_with_mode(15),
        &extras_inv,
    );
    let inv_did = find_first_drawing_id(&pkg_inv);
    let inv_layout =
        layout_document_full(&pkg_inv, &measurer, None, &LayoutOptions::default()).expect("lay");
    let inv_db = find_inline_drawing_box(&inv_layout, inv_did);
    // Synthesized BasicBlockList emits shape.runs (not composite_textbox_blocks).
    assert!(inv_db.diagram_shapes.iter().any(|s| !s.runs.is_empty()));
}

#[test]
fn smartart_all_eleven_families_and_org_chart_assistants_and_caps() {
    use kurbo::Rect;
    use rocx_contracts::{
        NodeId, PartId, ShapeStrokeDash, SmartArtColorPalette, SmartArtLayoutKind,
    };
    use rocx_layout::{ThemeCatalog, smartart::synthesize_smartart_shapes};
    use rocx_store::{MAX_SMARTART_NODES, SmartArtNode, SmartArtNodeRole, SmartArtSpec};

    let measurer = bundled_measurer();
    let theme = ThemeCatalog::default();
    let part_id = PartId::new("word/document.xml").unwrap();
    let bounds = Rect::new(0.0, 0.0, 320.0, 200.0);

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
    let sample_nodes = vec![
        SmartArtNode {
            id: "r1".to_owned(),
            label: "Root".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: vec![
                SmartArtNode {
                    id: "a1".to_owned(),
                    label: "Advisor".to_owned(),
                    role: SmartArtNodeRole::Assistant,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "c1".to_owned(),
                    label: "Child 1".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        },
        SmartArtNode {
            id: "r2".to_owned(),
            label: "Phase 2".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        },
        SmartArtNode {
            id: "r3".to_owned(),
            label: "Phase 3".to_owned(),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        },
    ];

    for layout in all_layouts {
        let spec = SmartArtSpec {
            layout,
            palette: SmartArtColorPalette::Colorful,
            width_emu: 4_064_000,
            height_emu: 2_540_000,
            nodes: sample_nodes.clone(),
        };
        let shapes =
            synthesize_smartart_shapes(&spec, bounds, &theme, Some(&measurer), &part_id, NodeId(1));
        assert!(!shapes.is_empty(), "empty synthesis for {layout:?}");
        for s in &shapes {
            assert!(s.rect.x0 >= 0.0 && s.rect.y0 >= 0.0);
            assert!(s.rect.x1 <= bounds.x1 + 1.0 && s.rect.y1 <= bounds.y1 + 1.0);
        }
        if layout == SmartArtLayoutKind::OrgChart {
            // OrgChart renders the assistant card with a dashed stroke distinct from subordinate cards.
            assert!(
                shapes
                    .iter()
                    .any(|s| s.stroke_dash == ShapeStrokeDash::Dash),
                "expected dashed assistant card in OrgChart"
            );
        }
        if layout == SmartArtLayoutKind::RadialVenn {
            assert!(
                shapes
                    .iter()
                    .any(|s| s.style_extras.as_ref().is_some_and(|e| e.fill_alpha < 0.9)),
                "expected translucent overlapping circles in RadialVenn"
            );
        }
    }

    // Bounding cap check: 64 nodes + depth 7 truncates cleanly without panic.
    let mut deep = SmartArtNode {
        id: "d7".to_owned(),
        label: "Depth7".to_owned(),
        role: SmartArtNodeRole::Subordinate,
        children: Vec::new(),
    };
    for lvl in (1..=6).rev() {
        deep = SmartArtNode {
            id: format!("d{lvl}"),
            label: format!("Depth{lvl}"),
            role: SmartArtNodeRole::Subordinate,
            children: vec![deep],
        };
    }
    let mut wide: Vec<SmartArtNode> = (0..MAX_SMARTART_NODES)
        .map(|i| SmartArtNode {
            id: format!("w{i}"),
            label: format!("W{i}"),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        })
        .collect();
    wide[0] = deep;
    let capped_shapes = synthesize_smartart_shapes(
        &SmartArtSpec {
            layout: SmartArtLayoutKind::OrgChart,
            palette: SmartArtColorPalette::Accent1,
            width_emu: 4_572_000,
            height_emu: 2_743_200,
            nodes: wide,
        },
        bounds,
        &theme,
        Some(&measurer),
        &part_id,
        NodeId(2),
    );
    assert!(!capped_shapes.is_empty());
}
