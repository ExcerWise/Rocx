use super::*;

#[test]
fn border_rect_to_path_honors_edge_kind_even_when_narrow_or_short() {
    let narrow_top = BorderBox {
        edge: BorderEdgeKind::Top,
        rect: kurbo::Rect::new(10.0, 20.0, 11.0, 26.0),
        style_val: Arc::from("single"),
        width_pt: 6.0,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    };
    let top_path = border_rect_to_path(&narrow_top);
    assert_eq!(
        top_path.elements(),
        &[
            kurbo::PathEl::MoveTo(kurbo::Point::new(10.0, 23.0)),
            kurbo::PathEl::LineTo(kurbo::Point::new(11.0, 23.0)),
        ]
    );

    let short_left = BorderBox {
        edge: BorderEdgeKind::Left,
        rect: kurbo::Rect::new(10.0, 20.0, 16.0, 21.0),
        style_val: Arc::from("single"),
        width_pt: 6.0,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    };
    let left_path = border_rect_to_path(&short_left);
    assert_eq!(
        left_path.elements(),
        &[
            kurbo::PathEl::MoveTo(kurbo::Point::new(13.0, 20.0)),
            kurbo::PathEl::LineTo(kurbo::Point::new(13.0, 21.0)),
        ]
    );
}

#[test]
fn looks_like_svg_handles_multibyte_utf8_comment_across_byte_256() {
    let mut payload = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- ");
    // Pad with 3-byte UTF-8 glyphs so byte 256 splits a multi-byte character.
    while payload.len() < 320 {
        payload.push('\u{2014}');
    }
    payload
        .push_str(" -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>");
    assert!(looks_like_svg("word/media/image1.bin", payload.as_bytes()));
}

#[test]
fn repeated_svg_placements_reuse_cached_usvg_tree_and_keep_invalid_svg_uncached() {
    use std::collections::BTreeMap;

    use rocx_contracts::{NodeId, PartId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_layout::DrawingBox;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::super::{CachedMedia, PaintCtx, PaintOptions, paint_embedded_drawing_media};
    use crate::PageDisplayList;
    use crate::images::translate_svg_to_commands;

    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect x="2" y="2" width="36" height="16" fill="#224488"/>
        </svg>"##;
    let bad_svg =
        br#"<!DOCTYPE svg [<!ENTITY lol "lol">]><svg xmlns="http://www.w3.org/2000/svg"/>"#;

    let doc_xml = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/logo.svg"/><Relationship Id="rIdBadSvg" Type="{REL_TYPE_IMAGE}" Target="media/bad.svg"/></Relationships>"#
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
        ("word/media/logo.svg".to_owned(), svg_bytes.as_slice()),
        ("word/media/bad.svg".to_owned(), bad_svg.as_slice()),
    ];
    let zip = write_zip_deterministic(&parts).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let options = PaintOptions::default();
    let mut ctx = PaintCtx {
        pkg: &pkg,
        fonts: &fonts,
        options: &options,
        view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: BTreeMap::new(),
        language_tag: super::super::LanguageTagPaintState::default(),
        line_number_color: crate::Rgba8::rgb(0x66, 0x66, 0x66),
        active_text_warp: None,
    };
    let part_id = PartId::new("word/document.xml").unwrap();

    let make_drawing = |rect: kurbo::Rect, rot: f64, flip_h: bool| DrawingBox {
        part_id: part_id.clone(),
        node_id: NodeId(1),
        rect,
        rotation_deg: rot,
        flip_h,
        flip_v: false,
        opacity: 1.0,
        crop: rocx_layout::CropRectFraction::default(),
        embed_rel_id: Some(Arc::from("rIdSvg")),
        vector_path: None,
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };

    let d1 = make_drawing(kurbo::Rect::new(72.0, 72.0, 152.0, 112.0), 0.0, false);
    let d2 = make_drawing(kurbo::Rect::new(200.0, 140.0, 280.0, 180.0), 15.0, true);

    let mut page1 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    paint_embedded_drawing_media(&mut ctx, &d1, "rIdSvg", &mut page1).expect("first svg");
    assert_eq!(ctx.media_cache.len(), 1);
    let first_ptr = match ctx.media_cache.values().next().unwrap() {
        CachedMedia::Svg(tree) => Arc::as_ptr(tree),
        _ => panic!("expected CachedMedia::Svg"),
    };

    let mut page2 = PageDisplayList::new(1, 612.0, 792.0).unwrap();
    paint_embedded_drawing_media(&mut ctx, &d2, "rIdSvg", &mut page2).expect("second svg");
    assert_eq!(ctx.media_cache.len(), 1);
    let second_ptr = match ctx.media_cache.values().next().unwrap() {
        CachedMedia::Svg(tree) => Arc::as_ptr(tree),
        _ => panic!("expected CachedMedia::Svg"),
    };
    assert_eq!(
        first_ptr, second_ptr,
        "repeated SVG placements must share the same parsed Arc<usvg::Tree>"
    );

    let expected1 =
        translate_svg_to_commands(svg_bytes, d1.rect, d1.rotation_deg, d1.flip_h, d1.flip_v)
            .expect("direct translate 1");
    let expected2 =
        translate_svg_to_commands(svg_bytes, d2.rect, d2.rotation_deg, d2.flip_h, d2.flip_v)
            .expect("direct translate 2");
    assert_eq!(page1.commands, expected1);
    assert_eq!(page2.commands, expected2);

    // Invalid SVG must return PaintError::InvalidSvg and stay out of media_cache.
    let mut bad_drawing = d1;
    bad_drawing.embed_rel_id = Some(Arc::from("rIdBadSvg"));
    let err = paint_embedded_drawing_media(&mut ctx, &bad_drawing, "rIdBadSvg", &mut page1)
        .expect_err("DTD SVG must fail");
    assert!(matches!(err, crate::PaintError::InvalidSvg(_)));
    assert_eq!(ctx.media_cache.len(), 1, "invalid SVG must not be cached");
}

#[test]
fn paint_all_markup_emits_author_colored_runs_decorations_change_bars_and_comment_highlights() {
    use std::collections::BTreeSet;

    use rocx_contracts::{AuthorColorIndex, MarkupFilter, MarkupViewMode};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};

    use crate::{AUTHOR_MARKUP_PALETTE, author_markup_color, paint_document_layout_with_semantics};

    let unique: BTreeSet<(u8, u8, u8, u8)> = AUTHOR_MARKUP_PALETTE
        .iter()
        .map(|c| (c.r, c.g, c.b, c.a))
        .collect();
    assert_eq!(unique.len(), 8);
    assert_eq!(
        author_markup_color(AuthorColorIndex(15)),
        AUTHOR_MARKUP_PALETTE[7]
    );

    let pkg = build_markup_test_pkg();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout_mode = |mode: MarkupViewMode| {
        layout_document_full(
            &pkg,
            &measurer,
            None,
            &LayoutOptions {
                markup_mode: mode,
                markup_filter: MarkupFilter::default(),
                ..LayoutOptions::default()
            },
        )
        .expect("layout")
    };

    let all_layout = layout_mode(MarkupViewMode::AllMarkup);
    let simple_layout = layout_mode(MarkupViewMode::SimpleMarkup);
    let no_layout = layout_mode(MarkupViewMode::NoMarkup);
    let orig_layout = layout_mode(MarkupViewMode::Original);

    let alice_idx = all_layout.pages[0].author_colors["Alice"];
    let bob_idx = all_layout.pages[0].author_colors["Bob"];
    assert_ne!(author_markup_color(alice_idx), author_markup_color(bob_idx));

    let all_opts = super::super::PaintOptions {
        markup_mode: MarkupViewMode::AllMarkup,
        show_comment_highlights: true,
        active_comment_id: Some("1".to_owned()),
        ..super::super::PaintOptions::default()
    };
    let (all_pages, all_sems) =
        paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_opts)
            .expect("paint all markup");
    assert_all_markup_page(
        &all_pages[0],
        &all_sems[0],
        all_layout.pages[0].content_rect.x0,
        alice_idx,
        bob_idx,
    );

    let all_no_active = super::super::PaintOptions {
        active_comment_id: None,
        ..all_opts.clone()
    };
    let (all_no_active_pages, _) =
        paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_no_active)
            .expect("paint without active comment");
    assert_ne!(
        all_pages[0].content_hash(),
        all_no_active_pages[0].content_hash()
    );

    let all_no_hl = super::super::PaintOptions {
        show_comment_highlights: false,
        ..all_opts
    };
    let (all_no_hl_pages, _) =
        paint_document_layout_with_semantics(&all_layout, &pkg, &fonts, &all_no_hl)
            .expect("paint without comment highlights");
    assert_ne!(
        all_pages[0].content_hash(),
        all_no_hl_pages[0].content_hash()
    );

    let (no_pages, _) = paint_document_layout_with_semantics(
        &no_layout,
        &pkg,
        &fonts,
        &super::super::PaintOptions::default(),
    )
    .expect("paint no markup");
    assert_ne!(all_pages[0].content_hash(), no_pages[0].content_hash());

    assert_simple_and_suppressed_modes(
        &pkg,
        &fonts,
        &all_layout,
        &simple_layout,
        &no_layout,
        &orig_layout,
    );
}

#[test]
fn semantic_collector_aligns_utf16_run_texts_under_filtered_layout_and_mismatched_paint_mode() {
    use std::collections::BTreeSet;

    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::paint_document_layout_with_semantics;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">bobdel </w:delText></w:r></w:del>
                  <w:ins w:id="12" w:author="Alice"><w:r><w:t>tail</w:t></w:r></w:ins>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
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
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let mut hidden_authors = BTreeSet::new();
    hidden_authors.insert("Bob".to_owned());
    let filter = MarkupFilter {
        hidden_authors,
        ..MarkupFilter::default()
    };
    let filtered_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: filter.clone(),
            ..LayoutOptions::default()
        },
    )
    .expect("filtered layout");
    assert_eq!(filtered_layout.markup_mode, MarkupViewMode::AllMarkup);
    assert_eq!(filtered_layout.markup_filter, filter);

    for paint_opts in [
        super::super::PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..super::super::PaintOptions::default()
        },
        super::super::PaintOptions::default(),
    ] {
        let (_pages, sems) =
            paint_document_layout_with_semantics(&filtered_layout, &pkg, &fonts, &paint_opts)
                .expect("paint filtered layout");
        let joined: String = sems[0]
            .run_texts
            .values()
            .map(|r| r.text.as_ref())
            .collect();
        assert_eq!(joined, "Keep added tail");
        assert!(sems[0].run_texts.values().all(|r| !r.text.is_empty()));
    }
}

#[test]
fn painter_covers_decorations_tables_headings_lists_links_overlays_and_external_rel_rejection() {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::{MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, SelectionRect, layout_document_full};
    use rocx_proof::ProofEngine;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintError, PaintOptions, PdfBlockRole, paint_document_layout,
        paint_document_layout_with_semantics,
    };

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:body>
                <w:bookmarkStart w:id="0" w:name="top"/><w:bookmarkEnd w:id="0"/>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/><w:pBdr><w:bottom w:val="single" w:sz="12" w:color="112233"/></w:pBdr><w:shd w:val="clear" w:fill="EFEFEF"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:hyperlink r:id="rIdExt"><w:r><w:rPr><w:u w:val="single"/><w:strike/><w:dstrike/><w:highlight w:val="yellow"/><w:vertAlign w:val="superscript"/></w:rPr><w:t>Link teh </w:t></w:r></w:hyperlink><w:hyperlink w:anchor="top"><w:r><w:t>Bm</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="Pic" descr="Sample Alt"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdImg"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/p.png"/><Relationship Id="rIdExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org" TargetMode="External"/></Relationships>"#
    );
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::new(4, 4)
        .write_to(&mut png_buf, ImageFormat::Png)
        .expect("png");
    let png_bytes = png_buf.into_inner();
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
        ("word/media/p.png".to_owned(), png_bytes.as_slice()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout");

    let opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: vec![SelectionRect {
            page_index: 0,
            rect: kurbo::Rect::new(72.0, 72.0, 140.0, 86.0),
        }],
        markup_mode: MarkupViewMode::AllMarkup,
        show_comment_highlights: true,
        ..PaintOptions::default()
    };
    let (pages, sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &opts).expect("paint");
    assert!(
        pages[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. }))
    );
    assert!(
        sems[0]
            .blocks
            .iter()
            .any(|b| b.role == PdfBlockRole::Heading(1))
    );
    assert!(sems[0].links.iter().any(|l| l.is_internal_bookmark));

    let doc_ext_img = doc_xml.replace(r#"r:embed="rIdImg""#, r#"r:embed="rIdExt""#);
    let entries_bad = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_ext_img.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
        ("word/media/p.png".to_owned(), png_bytes.as_slice()),
    ];
    let pkg_bad = OoxmlPackage::from_bytes(
        &write_zip_deterministic(&entries_bad).expect("bad zip"),
        &ResourceLimits::DEFAULT,
    )
    .expect("bad pkg")
    .0;
    let bad_layout = layout_document_full(&pkg_bad, &measurer, None, &LayoutOptions::default())
        .expect("bad layout");
    assert!(matches!(
        paint_document_layout(&bad_layout, &pkg_bad, &fonts, &PaintOptions::default()),
        Err(PaintError::ExternalRelationshipRejected { .. })
    ));
}

#[test]
fn picture_bullet_resolves_numbering_rels_and_emits_draw_image() {
    use std::io::Cursor;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, PositionedRunKind, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, paint_document_layout};

    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let v_ns = "urn:schemas-microsoft-com:vml";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let a_ns = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let pic_ns = "http://schemas.openxmlformats.org/drawingml/2006/picture";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>VML Picture Bullet</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>DML Picture Bullet</w:t></w:r></w:p>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style>
            </w:styles>"#
    );
    let num_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:v="{v_ns}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}" xmlns:pic="{pic_ns}">
              <w:numPicBullet w:numPicBulletId="0">
                <w:pict><v:shape style="width:11pt;height:11pt"><v:imagedata r:id="rIdPbVml"/></v:shape></w:pict>
              </w:numPicBullet>
              <w:numPicBullet w:numPicBulletId="1">
                <w:drawing><wp:inline><wp:extent cx="152400" cy="152400"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rIdPbDml"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>
              </w:numPicBullet>
              <w:abstractNum w:abstractNumId="0">
                <w:lvl w:ilvl="0">
                  <w:numFmt w:val="bullet"/>
                  <w:lvlPicBulletId w:val="0"/>
                  <w:lvlText w:val="•"/>
                  <w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>
                </w:lvl>
                <w:lvl w:ilvl="1">
                  <w:numFmt w:val="bullet"/>
                  <w:lvlPicBulletId w:val="1"/>
                  <w:lvlText w:val="◦"/>
                  <w:pPr><w:ind w:left="1440" w:hanging="360"/></w:pPr>
                </w:lvl>
              </w:abstractNum>
              <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
            </w:numbering>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/></Relationships>"#
    );
    let num_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdPbVml" Type="{REL_TYPE_IMAGE}" Target="media/pb_vml.png"/><Relationship Id="rIdPbDml" Type="{REL_TYPE_IMAGE}" Target="media/pb_dml.png"/></Relationships>"#
    );
    let mut png_buf = Cursor::new(Vec::new());
    ImageBuffer::<Rgba<u8>, Vec<u8>>::from_pixel(4, 4, Rgba([220, 40, 40, 255]))
        .write_to(&mut png_buf, ImageFormat::Png)
        .expect("png");
    let png_bytes = png_buf.into_inner();
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/numbering.xml.rels".to_owned(),
            num_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/numbering.xml".to_owned(), num_xml.as_bytes()),
        ("word/media/pb_vml.png".to_owned(), png_bytes.as_slice()),
        ("word/media/pb_dml.png".to_owned(), png_bytes.as_slice()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let p0 = match &layout.pages[0].columns[0].blocks[0] {
        rocx_layout::BlockBox::Paragraph(p) => p,
        _ => panic!("expected paragraph"),
    };
    let p1 = match &layout.pages[0].columns[0].blocks[1] {
        rocx_layout::BlockBox::Paragraph(p) => p,
        _ => panic!("expected paragraph"),
    };
    assert!(p0.lines[0].list_bullet_image.is_some());
    assert!(p1.lines[0].list_bullet_image.is_some());
    assert!(
        !p0.lines[0]
            .runs
            .iter()
            .any(|r| r.kind == PositionedRunKind::ListMarker),
        "picture bullet must override text ListMarker run"
    );

    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let draw_images: Vec<kurbo::Rect> = pages[0]
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::DrawImage { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(
        draw_images.len(),
        2,
        "expected 2 DrawImage commands for 2 picture bullets"
    );
    assert!((draw_images[0].width() - 11.0).abs() < 0.01);
    assert!((draw_images[0].height() - 11.0).abs() < 0.01);
    assert!((draw_images[1].width() - 12.0).abs() < 0.01);
    assert!((draw_images[1].height() - 12.0).abs() < 0.01);
}

#[test]
fn styled_border_geometry_covers_all_compound_wave_inset_and_orientation_variants() {
    use super::super::styled_border_geometry::{
        build_wave_segment_path, emit_styled_border_geometry, tint_border_color,
    };
    use crate::{PageDisplayList, Rgba8};

    let base = Rgba8::rgb(0x40, 0x80, 0xC0);
    assert!(tint_border_color(base, true).r > base.r);
    assert!(tint_border_color(base, false).r < base.r);

    // Degenerate zero-length wave falls back to 2-point segment without NaN.
    let zero_wave = build_wave_segment_path(
        kurbo::Point::new(10.0, 10.0),
        kurbo::Point::new(10.0, 10.0),
        0.0,
        1.0,
        1.0,
        2.0,
        0.0,
    );
    assert_eq!(zero_wave.elements().len(), 2);

    let mut horiz = kurbo::BezPath::new();
    horiz.move_to((10.0, 20.0));
    horiz.line_to((110.0, 20.0));
    let mut vert = kurbo::BezPath::new();
    vert.move_to((20.0, 10.0));
    vert.line_to((20.0, 90.0));
    let mut diag = kurbo::BezPath::new();
    diag.move_to((10.0, 10.0));
    diag.line_to((60.0, 60.0));

    let styles = [
        "triple",
        "thinThickSmallGap",
        "thinThickMediumGap",
        "thinThickLargeGap",
        "thickThinSmallGap",
        "thickThinMediumGap",
        "thickThinLargeGap",
        "thinThickThinSmallGap",
        "thinThickThinMediumGap",
        "thinThickThinLargeGap",
        "inset",
        "outset",
        "wave",
        "doubleWave",
        "dashed",
        "dotted",
        "dotDash",
        "dotDotDash",
        "double",
        "single",
    ];

    for path in [&horiz, &vert, &diag] {
        for style in styles {
            let mut list = PageDisplayList::new(0, 200.0, 200.0).unwrap();
            emit_styled_border_geometry(style, path, base, 2.0, &mut list);
            assert!(
                !list.commands.is_empty(),
                "border style `{style}` must emit at least one stroke command"
            );
        }
    }
}

#[test]
fn procedural_shape_fill_covers_gradient_radial_pattern_and_degenerate_rect() {
    use rocx_layout::{GradientStop, RgbColor, ShapeFill};

    use super::super::paint_shape_fill::paint_procedural_shape_fill;
    use crate::PageDisplayList;

    let stops = Arc::from([
        GradientStop {
            pos: 0.0,
            color: RgbColor { r: 255, g: 0, b: 0 },
            alpha: 1.0,
        },
        GradientStop {
            pos: 1.0,
            color: RgbColor { r: 0, g: 0, b: 255 },
            alpha: 1.0,
        },
    ]);
    let linear = ShapeFill::LinearGradient {
        angle_deg: 45.0,
        stops: Arc::clone(&stops),
    };
    let radial = ShapeFill::RadialGradient {
        center_x: 0.5,
        center_y: 0.5,
        stops,
    };
    let pattern = ShapeFill::Pattern {
        preset: Arc::from("pct25"),
        fg_color: RgbColor { r: 0, g: 0, b: 0 },
        fg_alpha: 1.0,
        bg_color: RgbColor {
            r: 255,
            g: 255,
            b: 255,
        },
        bg_alpha: 0.5,
    };

    let mut empty_list = PageDisplayList::new(0, 100.0, 100.0).unwrap();
    paint_procedural_shape_fill(
        kurbo::Rect::new(0.0, 0.0, 0.0, 10.0),
        None,
        &linear,
        &mut empty_list,
    );
    assert!(empty_list.commands.is_empty());

    let rect = kurbo::Rect::new(10.0, 10.0, 60.0, 50.0);
    let mut vp = kurbo::BezPath::new();
    vp.move_to((0.0, 0.0));
    vp.line_to((1.0, 0.0));
    vp.line_to((0.5, 1.0));
    vp.close_path();

    for fill in [&linear, &radial, &pattern] {
        let mut list = PageDisplayList::new(0, 100.0, 100.0).unwrap();
        paint_procedural_shape_fill(rect, None, fill, &mut list);
        paint_procedural_shape_fill(rect, Some(&vp), fill, &mut list);
        assert_eq!(list.commands.len(), 2);
    }
}
