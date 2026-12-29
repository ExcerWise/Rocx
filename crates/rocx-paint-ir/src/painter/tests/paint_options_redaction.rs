use super::*;

#[test]
fn paint_options_redaction_rects_emit_topmost_opaque_rectangles_without_affecting_defaults() {
    use std::sync::Arc;

    use rocx_contracts::{RedactionStyle, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, Rgba8, paint_document_layout,
        paint_document_layout_with_semantics,
    };

    let defaults = PaintOptions::default();
    assert!(defaults.redaction_rects.is_empty());
    assert!(!defaults.redaction_preview_mode);

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Confidential page one line</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Page two body</w:t></w:r></w:p>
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
    assert_eq!(layout.pages.len(), 2);

    let baseline = paint_document_layout(&layout, &pkg, &fonts, &defaults).expect("baseline paint");
    let preview_empty = PaintOptions {
        redaction_preview_mode: true,
        ..PaintOptions::default()
    };
    let empty_preview_pages =
        paint_document_layout(&layout, &pkg, &fonts, &preview_empty).expect("empty preview");
    assert_eq!(
        baseline[0].content_hash(),
        empty_preview_pages[0].content_hash()
    );
    assert_eq!(
        baseline[1].content_hash(),
        empty_preview_pages[1].content_hash()
    );

    let black_rect = kurbo::Rect::new(72.0, 72.0, 260.0, 96.0);
    let white_rect = kurbo::Rect::new(72.0, 120.0, 220.0, 144.0);
    let page1_rect = kurbo::Rect::new(80.0, 80.0, 200.0, 100.0);
    let invalid_zero = kurbo::Rect::new(10.0, 10.0, 10.0, 40.0);
    let invalid_nan = kurbo::Rect::new(f64::NAN, 10.0, 50.0, 40.0);

    let opaque_opts = PaintOptions {
        redaction_rects: vec![
            (0, black_rect, RedactionStyle::Black),
            (0, white_rect, RedactionStyle::White),
            (1, page1_rect, RedactionStyle::Black),
            (0, invalid_zero, RedactionStyle::Black),
            (0, invalid_nan, RedactionStyle::Black),
            (99, black_rect, RedactionStyle::Black),
        ],
        redaction_preview_mode: false,
        ..PaintOptions::default()
    };
    let (opaque_pages, opaque_sem) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opaque_opts)
            .expect("opaque redaction paint");

    let p0_base_len = baseline[0].commands.len();
    assert_eq!(
        &opaque_pages[0].commands[..p0_base_len],
        &baseline[0].commands[..],
        "existing page commands must remain completely unchanged before redaction overlays"
    );
    let p0_tail = &opaque_pages[0].commands[p0_base_len..];
    assert!(
        matches!(
            p0_tail.first(),
            Some(DisplayCommand::FillRect { rect, color })
                if *rect == black_rect && *color == Rgba8::BLACK
        ),
        "expected opaque black FillRect first in page 0 tail, got {p0_tail:?}"
    );
    assert!(
        p0_tail.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { rect, color }
                if *rect == white_rect && *color == Rgba8::WHITE
        )),
        "expected opaque white FillRect for White style, got {p0_tail:?}"
    );
    assert!(
        p0_tail.iter().any(|c| matches!(
            c,
            DisplayCommand::StrokeRect { rect, color, width_pt }
                if *rect == white_rect && color.a == u8::MAX && *width_pt > 0.0
        )),
        "expected thin border StrokeRect for White style, got {p0_tail:?}"
    );
    assert_eq!(p0_tail.len(), 3, "unexpected extra commands: {p0_tail:?}");

    let p1_base_len = baseline[1].commands.len();
    assert_eq!(
        &opaque_pages[1].commands[p1_base_len..],
        &[DisplayCommand::FillRect {
            rect: page1_rect,
            color: Rgba8::BLACK,
        }]
    );
    assert!(
        !opaque_sem[0].blocks.is_empty(),
        "semantics should remain populated"
    );

    let preview_opts = PaintOptions {
        redaction_rects: vec![
            (0, black_rect, RedactionStyle::Black),
            (0, white_rect, RedactionStyle::White),
        ],
        redaction_preview_mode: true,
        ..PaintOptions::default()
    };
    let preview_pages =
        paint_document_layout(&layout, &pkg, &fonts, &preview_opts).expect("preview paint");
    let preview_tail = &preview_pages[0].commands[p0_base_len..];
    let preview_fills: Vec<Rgba8> = preview_tail
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::FillRect { color, .. } => Some(*color),
            _ => None,
        })
        .collect();
    assert_eq!(
        preview_fills.len(),
        2,
        "expected reddish translucent FillRect overlays in preview mode, got {preview_tail:?}"
    );
    for fill in &preview_fills {
        assert!(
            fill.r > fill.g && fill.r > fill.b && fill.a > 0 && fill.a < u8::MAX,
            "preview fill must be translucent reddish, got {fill:?}"
        );
    }
    assert!(
        !preview_tail
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePath { .. })),
        "preview mode must not emit diagonal hatch StrokePath commands, got {preview_tail:?}"
    );
    let preview_borders: Vec<(Rgba8, f64)> = preview_tail
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokeRect {
                color, width_pt, ..
            } => Some((*color, *width_pt)),
            _ => None,
        })
        .collect();
    assert_eq!(
        preview_borders.len(),
        2,
        "expected crisp reddish border StrokeRect overlays in preview mode, got {preview_tail:?}"
    );
    for (border, width_pt) in &preview_borders {
        assert!(
            border.r > border.g && border.r > border.b && border.a > 0,
            "preview border must be reddish, got {border:?}"
        );
        assert!(
            (*width_pt - 1.0).abs() < 1e-6,
            "preview border width_pt must be 1.0, got {width_pt}"
        );
    }

    let dark_preview_opts = PaintOptions {
        dark_canvas: true,
        ..preview_opts
    };
    let dark_baseline = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        },
    )
    .expect("dark baseline");
    let dark_preview_pages =
        paint_document_layout(&layout, &pkg, &fonts, &dark_preview_opts).expect("dark preview");
    let dark_tail = &dark_preview_pages[0].commands[dark_baseline[0].commands.len()..];
    let Some(DisplayCommand::FillRect {
        color: dark_fill, ..
    }) = dark_tail.first()
    else {
        panic!("expected dark preview FillRect, got {dark_tail:?}");
    };
    assert!(
        dark_fill.r > dark_fill.g && dark_fill.r > dark_fill.b && dark_fill.a > 0,
        "dark preview fill must be reddish, got {dark_fill:?}"
    );
    assert_ne!(
        *dark_fill, preview_fills[0],
        "dark canvas preview must use distinct reddish tint"
    );
}

#[test]
fn redaction_overlays_cover_headers_images_and_artifact_semantics() {
    use std::sync::Arc;

    use rocx_contracts::{RedactionStyle, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_HEADER,
        REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
        WML_NS, WP_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, PdfBlockRole, paint_document_layout_with_semantics};

    let mut png_buf = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 40, 200, 255]));
    img.write_to(
        &mut std::io::Cursor::new(&mut png_buf),
        image::ImageFormat::Png,
    )
    .expect("png");

    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header Secret</w:t></w:r></w:p></w:hdr>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Img"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Img"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rHdr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/></Relationships>"#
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
        ("word/media/img1.png".to_owned(), &png_buf),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let cover_rect = kurbo::Rect::new(0.0, 0.0, 612.0, 792.0);
    let opts = PaintOptions {
        redaction_rects: vec![(0, cover_rect, RedactionStyle::Black)],
        ..PaintOptions::default()
    };
    let (pages, sem) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts).expect("paint");
    let cmds = &pages[0].commands;
    let last_idx = cmds.len() - 1;
    assert!(matches!(
        cmds[last_idx],
        DisplayCommand::FillRect { rect, .. } if rect == cover_rect
    ));
    let last_glyph_or_image = cmds[..last_idx]
        .iter()
        .rposition(|c| {
            matches!(
                c,
                DisplayCommand::DrawGlyphRun { .. }
                    | DisplayCommand::DrawGlyphRunStyled { .. }
                    | DisplayCommand::DrawImage { .. }
            )
        })
        .expect("expected glyph and image commands before redaction");
    assert!(last_glyph_or_image < last_idx);
    assert!(
        cmds[..last_idx]
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. })),
        "expected DrawImage before redaction"
    );
    assert!(
        sem[0]
            .blocks
            .iter()
            .any(|b| b.role == PdfBlockRole::Artifact && b.end_cmd == cmds.len()),
        "redaction command must be bracketed inside Artifact semantic node"
    );
}

#[test]
fn strict_predecoded_media_paints_pretranslated_svg_without_raw_parsing() {
    use std::collections::BTreeMap;

    use rocx_contracts::{PartId, ShapeStrokeDash};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_layout::{CropRectFraction, DrawingBox};

    use super::super::{PaintCtx, paint_embedded_drawing_media};
    use crate::{
        DisplayCommand, PageDisplayList, PaintOptions, PredecodedMediaCache, PredecodedMediaEntry,
        Rgba8, translate_svg_intrinsic,
    };

    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect x="0" y="0" width="100" height="50" fill="#224466"/></svg>"##;
    let (w_px, h_px, cmds) = translate_svg_intrinsic(svg).expect("intrinsic svg");
    assert!((w_px - 100.0).abs() < 1e-6);
    assert!((h_px - 50.0).abs() < 1e-6);
    assert!(!cmds.is_empty());

    let media_part = PartId::new("word/media/vector1.svg").unwrap();
    let main_part = PartId::new("word/document.xml").unwrap();
    let mut pkg = rocx_store::OoxmlPackage::new_blank();
    // Put intentionally invalid bytes in raw_parts to prove strict mode never invokes usvg on them.
    rocx_store::ensure_raw_part(
        &mut pkg,
        media_part.clone(),
        "image/svg+xml",
        b"corrupt".to_vec(),
    )
    .unwrap();
    let rid = rocx_store::add_relationship(
        &mut pkg,
        Some(&main_part),
        rocx_store::REL_TYPE_IMAGE,
        "media/vector1.svg",
        rocx_store::TargetMode::Internal,
    )
    .unwrap();

    let mut cache = PredecodedMediaCache::new();
    cache.insert(
        media_part,
        PredecodedMediaEntry::Svg {
            width_px: w_px,
            height_px: h_px,
            commands: Arc::from(cmds),
        },
    );
    let opts = PaintOptions {
        predecoded_media: Some(Arc::new(cache)),
        strict_predecoded_media: true,
        ..PaintOptions::default()
    };
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut ctx = PaintCtx {
        pkg: &pkg,
        fonts: &fonts,
        options: &opts,
        view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: BTreeMap::new(),
        language_tag: super::super::LanguageTagPaintState::default(),
        line_number_color: Rgba8::BLACK,
        active_text_warp: None,
    };
    let drawing = DrawingBox {
        node_id: rocx_contracts::NodeId(1),
        part_id: main_part,
        embed_rel_id: Some(Arc::from(rid.as_str())),
        rect: kurbo::Rect::new(10.0, 20.0, 210.0, 120.0),
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    paint_embedded_drawing_media(&mut ctx, &drawing, &rid, &mut list)
        .expect("pretranslated svg paints");
    assert!(
        list.commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
        "expected vector fill command from pretranslated svg"
    );

    let strict_empty = PaintOptions {
        predecoded_media: None,
        strict_predecoded_media: true,
        ..PaintOptions::default()
    };
    let mut strict_ctx = PaintCtx {
        pkg: &pkg,
        fonts: &fonts,
        options: &strict_empty,
        view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: BTreeMap::new(),
        language_tag: super::super::LanguageTagPaintState::default(),
        line_number_color: Rgba8::BLACK,
        active_text_warp: None,
    };
    let mut empty_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    paint_embedded_drawing_media(&mut strict_ctx, &drawing, &rid, &mut empty_list)
        .expect("strict mode skips unverified raw part safely");
    assert!(empty_list.commands.is_empty());
}

#[test]
fn paint_single_page_layout_matches_full_paint_and_checks_bounds() {
    let pkg = rocx_store::OoxmlPackage::new_blank();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let layout = rocx_layout::layout_document_full(
        &pkg,
        &measurer,
        None,
        &rocx_layout::LayoutOptions::default(),
    )
    .expect("layout");
    let opts = crate::PaintOptions::default();
    let full =
        super::super::paint_document_layout(&layout, &pkg, &fonts, &opts).expect("full paint");
    let single = super::super::paint_single_page_layout(&layout, 0, &pkg, &fonts, &opts)
        .expect("single paint");
    assert_eq!(single.content_hash(), full[0].content_hash());
    assert_eq!(single, full[0]);
    assert!(super::super::paint_single_page_layout(&layout, 99, &pkg, &fonts, &opts).is_err());
}

#[test]
fn paint_document_layout_with_diagnostics_captures_border_and_media_fallbacks() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS, WP_NS,
        write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>
                <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Missing"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Missing"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rMissing"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgBorders><w:top w:val="customArtClipBorder" w:sz="12" w:space="4" w:color="000000"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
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
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let layout = rocx_layout::layout_document_full(
        &pkg,
        &measurer,
        None,
        &rocx_layout::LayoutOptions::default(),
    )
    .expect("layout");
    let opts = crate::PaintOptions::default();
    let (_pages, _sem, diag) =
        super::super::paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &opts)
            .expect("paint with diagnostics");
    let entries = diag.entries();
    assert!(entries.iter().any(|e| {
        e.kind == rocx_contracts::FidelityDiagnosticKind::UnsupportedBorderStyle
            && e.code == "border_fallback_solid"
    }));
    assert!(entries.iter().any(|e| {
        e.kind == rocx_contracts::FidelityDiagnosticKind::MissingMediaRelationship
            && e.code == "unresolved_rel_id"
    }));
}

#[test]
fn language_tags_paint_distinct_backgrounds_and_border_pills() {
    use rocx_contracts::{DocumentViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout};

    assert!(!VisualAidPaintConfig::default().show_language_tags);

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Main English text. </w:t></w:r><w:r><w:rPr><w:lang w:val="pt-BR"/></w:rPr><w:t>Texto em Portugues</w:t></w:r></w:p>
                <w:p><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t>Deutscher Text</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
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
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(std::sync::Arc::new(FontRegistry::new(
        DiscoveryMode::BundledOnly,
    )));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let base_pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("base");

    let lang_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_language_tags: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let lang_pages = paint_document_layout(&layout, &pkg, &fonts, &lang_opts).expect("lang");
    assert!(lang_pages[0].commands.len() > base_pages[0].commands.len());

    let stroke_rects: Vec<_> = lang_pages[0]
        .commands
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokeRect { rect, color, .. } => Some((*rect, *color)),
            _ => None,
        })
        .collect();
    assert_eq!(
        stroke_rects.len(),
        2,
        "expected 2 language pill borders (BR and DE)"
    );
    assert_ne!(
        stroke_rects[0].1, stroke_rects[1].1,
        "each language gets a distinct color"
    );
    assert!(stroke_rects[0].0.x0 < layout.pages[0].content_rect.x0);

    // With Style Spotlight also enabled, Language Tag pills shift to the right text border.
    let both_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            show_language_tags: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let both_pages = paint_document_layout(&layout, &pkg, &fonts, &both_opts).expect("both");
    let right_lang_pills: Vec<_> = both_pages[0]
        .commands
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokeRect { rect, .. }
                if rect.x0 > layout.pages[0].content_rect.x1 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(right_lang_pills.len(), 2);

    // Outline mode suppresses Language Tags.
    let mut outline_layout = layout;
    outline_layout.view_mode = DocumentViewMode::Outline;
    let outline_pages =
        paint_document_layout(&outline_layout, &pkg, &fonts, &lang_opts).expect("outline");
    assert!(
        !outline_pages[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
    );
}

#[test]
fn diagonal_table_cell_borders_and_table_caption_semantics_paint_cleanly() {
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, PdfBlockRole, StrokeDash, VisualAidPaintConfig,
        paint_document_layout, paint_document_layout_with_semantics,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="6000" w:type="dxa"/>
                        <w:tblLayout w:type="fixed"/>
                        <w:tblCaption w:val="Matrix Title"/>
                        <w:tblDescription w:val="Diagonal cross-check table"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="720" w:hRule="exact"/></w:trPr>
                        <w:tc>
                            <w:tcPr>
                                <w:tcBorders>
                                    <w:tl2br w:val="single" w:sz="8" w:color="CC0000"/>
                                    <w:tr2bl w:val="double" w:sz="12" w:color="00CC00"/>
                                </w:tcBorders>
                            </w:tcPr>
                            <w:p><w:r><w:t>Cell0</w:t></w:r></w:p>
                        </w:tc>
                        <w:tc>
                            <w:tcPr>
                                <w:tcBorders>
                                    <w:tl2br w:val="dashed" w:sz="8" w:color="0000CC"/>
                                    <w:tr2bl w:val="dotted" w:sz="6" w:color="555555"/>
                                </w:tcBorders>
                            </w:tcPr>
                            <w:p><w:r><w:t>Cell1</w:t></w:r></w:p>
                        </w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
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
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(std::sync::Arc::new(FontRegistry::new(
        DiscoveryMode::BundledOnly,
    )));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let (lists, sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint with semantics");
    let cmds = &lists[0].commands;
    let has_single_diag = cmds.iter().any(|c| match c {
        DisplayCommand::StrokePath { path, color, .. }
            if *color == crate::Rgba8::rgb(0xCC, 0x00, 0x00) =>
        {
            matches!(
                path.elements(),
                [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)]
                    if (p1.x - p0.x) > 100.0 && (p1.y - p0.y) > 20.0
            )
        }
        _ => false,
    });
    assert!(has_single_diag, "expected tl2br single diagonal stroke");

    let has_double_diag = cmds.iter().any(|c| match c {
        DisplayCommand::StrokePathStyled {
            path,
            color,
            dash: StrokeDash::Double,
            ..
        } if *color == crate::Rgba8::rgb(0x00, 0xCC, 0x00) => {
            matches!(
                path.elements(),
                [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)]
                    if (p0.x - p1.x) > 100.0 && (p1.y - p0.y) > 20.0
            )
        }
        _ => false,
    });
    assert!(has_double_diag, "expected tr2bl double diagonal stroke");

    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled {
            dash: StrokeDash::Dashed,
            color,
            ..
        } if *color == crate::Rgba8::rgb(0x00, 0x00, 0xCC)
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled {
            dash: StrokeDash::Dotted,
            color,
            ..
        } if *color == crate::Rgba8::rgb(0x55, 0x55, 0x55)
    )));

    // Table semantic node carries formatted caption + description alt_text.
    let tbl_node = sems[0]
        .blocks
        .iter()
        .find(|n| n.role == PdfBlockRole::Table)
        .expect("table semantic node");
    assert_eq!(
        tbl_node.alt_text.as_deref(),
        Some("Matrix Title: Diagonal cross-check table")
    );

    // Diagonal borders alone must NOT suppress outer dotted table boundaries aid.
    let aid_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_table_boundaries: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let aid_pages = paint_document_layout(&layout, &pkg, &fonts, &aid_opts).expect("aid");
    assert!(aid_pages[0].commands.len() > lists[0].commands.len());
}
