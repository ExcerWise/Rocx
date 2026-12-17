use super::*;

#[test]
fn painter_covers_omml_wave_underline_tabs_watermark_and_svg() {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OMML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
        REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, VML_NS, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:m="{OMML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:pPr><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="5760"/></w:tabs></w:pPr>
                  <w:r><w:rPr><w:u w:val="wave" w:color="FF0000"/></w:rPr><w:t>Wave</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="double"/><w:sz w:val="28"/></w:rPr><w:t>Double</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="dotted"/></w:rPr><w:t>Dot</w:t></w:r>
                  <w:r><w:rPr><w:u w:val="thick"/></w:rPr><w:t>Thick</w:t></w:r>
                  <w:r><w:tab/></w:r>
                  <w:r><w:t>Right</w:t></w:r>
                </w:p>
                <w:p>
                  <m:oMath><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:r><m:t>2</m:t></m:r></m:den></m:f></m:oMath>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="SvgPic"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdSvg"/></pic:blipFill><pic:spPr><a:xfrm rot="5400000" flipH="1"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="3" name="RotPng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr><a:xfrm rot="5400000" flipV="1"/></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="PowerPlusWaterMarkObject1" style="width:200pt;height:60pt;rotation:315" fillcolor="silver"><v:textpath string="DRAFT"/></v:shape></w:pict></w:r></w:p></w:hdr>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/v.svg"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
    );
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#112233"/></svg>"##;
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(2, 2)
        .write_to(&mut png_buf, ImageFormat::Png)
        .unwrap();
    let png_bytes = png_buf.into_inner();
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/media/v.svg".to_owned(), svg_bytes.as_slice()),
        ("word/media/r.png".to_owned(), png_bytes.as_slice()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let (pages, _sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .unwrap();
    assert!(pages[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
    )));
    assert!(
        pages[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushTransform(_)))
    );
}

#[test]
fn drawing_opacity_and_crop_emit_balanced_paint_commands() {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="CropHalfPng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"><a:alphaModFix amt="50000"/></a:blip><a:srcRect l="25000" t="0" r="25000" b="0"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="2" name="HalfSvg"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdSvg"><a:alphaModFix amt="50000"/></a:blip></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="3" name="OpaquePng"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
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
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/v.svg"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
    );
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#112233"/></svg>"##;
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(4, 4)
        .write_to(&mut png_buf, ImageFormat::Png)
        .unwrap();
    let png_bytes = png_buf.into_inner();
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
        ("word/media/v.svg".to_owned(), svg_bytes.as_slice()),
        ("word/media/r.png".to_owned(), png_bytes.as_slice()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let (pages, _sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .unwrap();

    let cmds = &pages[0].commands;
    let draw_imgs: Vec<_> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::DrawImage { rect, opacity, .. } => Some((*rect, *opacity)),
            _ => None,
        })
        .collect();
    assert_eq!(draw_imgs.len(), 2);
    // First DrawImage is cropped 25% L + 25% R (vis_w = 0.5 -> full_w = 2 * 72 = 144 pt) and opacity 0.5.
    assert!((draw_imgs[0].0.width() - 144.0).abs() < 0.5);
    assert!((draw_imgs[0].1 - 0.5).abs() < 1e-4);
    // Second DrawImage is uncropped opaque PNG -> 36 pt wide, opacity 1.0.
    assert!((draw_imgs[1].0.width() - 36.0).abs() < 0.5);
    assert!((draw_imgs[1].1 - 1.0).abs() < 1e-4);

    // SVG PushOpacity(0.5) + PopOpacity balanced; crop PushClip/PopClip balanced.
    let push_op = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushOpacity(o) if (*o - 0.5).abs() < 1e-4))
        .count();
    let pop_op = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopOpacity))
        .count();
    assert_eq!(push_op, 1);
    assert_eq!(pop_op, 1);

    let push_clips = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushClip(_)))
        .count();
    let pop_clips = cmds
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopClip))
        .count();
    assert_eq!(push_clips, pop_clips);
    assert!(push_clips >= 1);
}

#[test]
fn paint_options_formatting_marks_off_by_default_and_emits_commands_when_enabled() {
    use std::sync::Arc;

    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{PaintOptions, paint_document_layout};

    let defaults = PaintOptions::default();
    assert!(!defaults.show_formatting_marks);

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r></w:p>
                <w:p><w:r><w:t>Next&#x200F;</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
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
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let pages_baseline =
        paint_document_layout(&layout, &pkg, &fonts, &defaults).expect("paint default");
    let opts_off = PaintOptions {
        show_formatting_marks: false,
        ..PaintOptions::default()
    };
    let pages_off = paint_document_layout(&layout, &pkg, &fonts, &opts_off).expect("paint off");
    assert_eq!(
        pages_off[0].commands.len(),
        pages_baseline[0].commands.len()
    );
    assert_eq!(
        pages_off[0].content_hash(),
        pages_baseline[0].content_hash()
    );

    let opts_on = PaintOptions {
        show_formatting_marks: true,
        ..PaintOptions::default()
    };
    let pages_on = paint_document_layout(&layout, &pkg, &fonts, &opts_on).expect("paint on");
    assert!(pages_on[0].commands.len() > pages_off[0].commands.len());
    assert_ne!(pages_on[0].content_hash(), pages_off[0].content_hash());
}

#[test]
fn paint_formatting_marks_handles_all_kinds_empty_paras_tables_headers_and_nan() {
    use std::sync::Arc;

    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{FormattingMarkBox, FormattingMarkKind, LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, paint_document_layout, paint_document_layout_with_semantics,
    };

    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t xml:space="preserve">hdr text</w:t></w:r></w:p></w:hdr>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}"><w:body>
                <w:p>
                    <w:r><w:t xml:space="preserve">a b</w:t><w:tab/><w:t>c&#x00A0;d</w:t><w:br/></w:r><w:dir w:val="rtl"><w:r><w:t>ef</w:t></w:r></w:dir>
                </w:p>
                <w:p/>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p>
                    <w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr>
                    <w:r><w:t>before sec</w:t></w:r>
                </w:p>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="4320" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tcPr><w:tcW w:w="4320" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t>cell</w:t><w:tab/><w:t>end</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>after sec</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rHdr"/>
                    <w:pgSz w:w="12240" w:h="15840"/>
                    <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                </w:sectPr>
            </w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/header1.xml".to_owned(), header_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let opts_on = PaintOptions {
        show_formatting_marks: true,
        ..PaintOptions::default()
    };
    let (pages_off, _) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("off");
    let (pages_on, sems_on) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts_on).expect("on");

    let count_mark_cmds = |cmds: &[DisplayCommand]| {
        cmds.iter()
            .filter(|c| {
                matches!(
                    c,
                    DisplayCommand::FillPath { color, .. }
                        | DisplayCommand::StrokePath { color, .. }
                        if *color == super::super::FORMATTING_MARK_RGBA
                )
            })
            .count()
    };
    assert_eq!(count_mark_cmds(&pages_off[0].commands), 0);
    assert!(count_mark_cmds(&pages_on[0].commands) >= 6);
    assert!(pages_on.len() >= 2);
    assert!(count_mark_cmds(&pages_on[1].commands) >= 2);
    assert!(sems_on[0].blocks.iter().any(|b| {
        b.role == crate::PdfBlockRole::Artifact && b.end_cmd > pages_off[0].commands.len()
    }));

    // Also test synthetic non-finite mark resilience on `emit_formatting_mark`.
    let mut synthetic = crate::PageDisplayList::new(0, 612.0, 792.0).expect("list");
    let nan_mark = FormattingMarkBox {
        kind: FormattingMarkKind::Space,
        x_pt: f64::NAN,
        baseline_y_pt: 100.0,
        font_size_pt: 11.0,
        advance_pt: 4.0,
    };
    super::super::emit_formatting_mark(&nan_mark, Some((72.0, 540.0)), &mut synthetic);
    assert!(synthetic.commands.is_empty());

    let page_mark = FormattingMarkBox {
        kind: FormattingMarkKind::PageBreak,
        x_pt: 72.0,
        baseline_y_pt: 120.0,
        font_size_pt: 11.0,
        advance_pt: 0.0,
    };
    super::super::emit_formatting_mark(&page_mark, None, &mut synthetic);
    assert_eq!(count_mark_cmds(&synthetic.commands), 1);

    let sec_mark = FormattingMarkBox {
        kind: FormattingMarkKind::SectionBreak,
        ..page_mark
    };
    super::super::emit_formatting_mark(&sec_mark, Some((72.0, 540.0)), &mut synthetic);
    assert_eq!(count_mark_cmds(&synthetic.commands), 3);

    let clean_pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("default");
    assert_eq!(clean_pages[0].content_hash(), pages_off[0].content_hash());
}

#[test]
fn dark_canvas_inverts_dark_ink_preserves_images_and_isolates_pdf_and_print_preview() {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::super::adapt_color_for_dark_canvas;
    use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout};

    assert!(!PaintOptions::default().dark_canvas);
    assert_eq!(
        adapt_color_for_dark_canvas(Rgba8::BLACK, false),
        Rgba8::BLACK
    );
    let adapted_black = adapt_color_for_dark_canvas(Rgba8::BLACK, true);
    assert!(adapted_black.r >= 200 && adapted_black.g >= 200 && adapted_black.b >= 200);
    let yellow = Rgba8::rgb(255, 220, 0);
    let adapted_yellow = adapt_color_for_dark_canvas(yellow, true);
    assert!(adapted_yellow.r >= 200 && adapted_yellow.g >= 180 && adapted_yellow.b < 80);

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:p>
                  <w:pPr><w:pBdr><w:bottom w:val="single" w:sz="8" w:color="000000"/></w:pBdr></w:pPr>
                  <w:r><w:rPr><w:color w:val="000000"/></w:rPr><w:t>Hello Dark Canvas</w:t></w:r>
                  <w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="Photo"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/r.png"/></Relationships>"#
    );
    let img = ImageBuffer::from_pixel(2, 2, Rgba([40_u8, 80_u8, 160_u8, 255_u8]));
    let mut png_buf = Cursor::new(Vec::new());
    img.write_to(&mut png_buf, ImageFormat::Png).unwrap();
    let png_bytes = png_buf.into_inner();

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
        ("word/media/r.png".to_owned(), png_bytes.as_slice()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let light_pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    let dark_opts = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };
    let dark_pages = paint_document_layout(&layout, &pkg, &fonts, &dark_opts).unwrap();

    assert_eq!(
        light_pages[0].commands.first(),
        Some(&DisplayCommand::FillRect {
            rect: kurbo::Rect::new(
                0.0,
                0.0,
                layout.pages[0].width_pt,
                layout.pages[0].height_pt
            ),
            color: Rgba8::WHITE,
        })
    );
    assert_eq!(
        dark_pages[0].commands.first(),
        Some(&DisplayCommand::FillRect {
            rect: kurbo::Rect::new(
                0.0,
                0.0,
                layout.pages[0].width_pt,
                layout.pages[0].height_pt
            ),
            color: Rgba8::rgb(0x1E, 0x1E, 0x1E),
        })
    );

    let light_glyph_color = light_pages[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
            _ => None,
        })
        .expect("light glyph");
    let dark_glyph_color = dark_pages[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
            _ => None,
        })
        .expect("dark glyph");
    assert_eq!(light_glyph_color, Rgba8::BLACK);
    assert!(dark_glyph_color.r >= 200 && dark_glyph_color.g >= 200 && dark_glyph_color.b >= 200);

    let dark_border_color = dark_pages[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::StrokePath { color, .. }
            | DisplayCommand::StrokePathStyled { color, .. } => Some(*color),
            _ => None,
        })
        .expect("dark border");
    assert!(dark_border_color.r >= 200 && dark_border_color.g >= 200 && dark_border_color.b >= 200);

    let light_img = light_pages[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
            _ => None,
        })
        .expect("light image");
    let dark_img = dark_pages[0]
        .commands
        .iter()
        .find_map(|c| match c {
            DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
            _ => None,
        })
        .expect("dark image");
    assert_eq!(light_img.rgba8, dark_img.rgba8);
}

#[test]
fn dark_canvas_adapts_shading_paper_watermarks_and_formatting_marks() {
    use super::super::{
        DARK_CANVAS_PAPER_RGBA, FORMATTING_MARK_RGBA, adapt_color_for_dark_canvas,
        adapt_paper_color_for_dark_canvas, adapt_shading_for_dark_canvas,
    };
    use crate::Rgba8;

    // Transparent colors remain transparent.
    assert_eq!(
        adapt_color_for_dark_canvas(Rgba8::rgba(0, 0, 0, 0), true),
        Rgba8::rgba(0, 0, 0, 0)
    );
    // Dark chromatic ink lifts in lightness while preserving hue dominance.
    let navy = Rgba8::rgb(18, 45, 130);
    let adapted_navy = adapt_color_for_dark_canvas(navy, true);
    assert!(adapted_navy.b > adapted_navy.r && adapted_navy.b > 150);

    // Paper adaptation maps white and near-white neutral to #1E1E1E, preserves dark paper.
    assert_eq!(
        adapt_paper_color_for_dark_canvas(Rgba8::WHITE, true),
        DARK_CANVAS_PAPER_RGBA
    );
    assert_eq!(
        adapt_paper_color_for_dark_canvas(Rgba8::rgb(245, 245, 245), true),
        DARK_CANVAS_PAPER_RGBA
    );
    let dark_paper = Rgba8::rgb(20, 28, 40);
    assert_eq!(
        adapt_paper_color_for_dark_canvas(dark_paper, true),
        dark_paper
    );
    let cream_paper = Rgba8::rgb(252, 246, 224);
    let adapted_cream = adapt_paper_color_for_dark_canvas(cream_paper, true);
    assert!(adapted_cream.r < 90 && adapted_cream.g < 90 && adapted_cream.b < 90);

    // White and near-black shading adapt onto dark surface without blinding #FFFFFF fills.
    let white_shd = adapt_shading_for_dark_canvas(Rgba8::WHITE, true);
    assert!(white_shd.r < 70 && white_shd.g < 70 && white_shd.b < 70);
    let black_shd = adapt_shading_for_dark_canvas(Rgba8::BLACK, true);
    assert!(black_shd.r >= 30 && black_shd.r < 80);

    // Bright yellow highlight shading dims cleanly while staying yellow-dominant.
    let yellow_shd = adapt_shading_for_dark_canvas(Rgba8::rgb(255, 255, 0), true);
    assert!(yellow_shd.r > 80 && yellow_shd.g > 80 && yellow_shd.b < 20);
    assert_eq!(
        adapt_shading_for_dark_canvas(Rgba8::rgb(255, 255, 0), false),
        Rgba8::rgb(255, 255, 0)
    );

    // Formatting marks remain visible with preserved alpha.
    let adapted_mark = adapt_color_for_dark_canvas(FORMATTING_MARK_RGBA, true);
    assert_eq!(adapted_mark.a, FORMATTING_MARK_RGBA.a);
    assert!(adapted_mark.b > adapted_mark.r);
}
