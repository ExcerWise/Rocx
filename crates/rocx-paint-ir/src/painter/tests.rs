use std::sync::Arc;

use rocx_layout::{BorderBox, BorderEdgeKind, RgbColor};

use super::{border_rect_to_path, looks_like_svg};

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

    use super::{CachedMedia, PaintCtx, PaintOptions, paint_embedded_drawing_media};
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
        language_tag: super::LanguageTagPaintState::default(),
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

fn build_markup_test_pkg() -> rocx_store::OoxmlPackage {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Keep </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">added </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText xml:space="preserve">removed </w:delText></w:r></w:del>
                  <w:moveFrom w:id="12" w:author="Alice"><w:r><w:delText xml:space="preserve">mvout </w:delText></w:r></w:moveFrom>
                  <w:moveTo w:id="13" w:author="Alice"><w:r><w:t xml:space="preserve">mvin </w:t></w:r></w:moveTo>
                  <w:r><w:rPr><w:b/><w:rPrChange w:id="14" w:author="Bob"><w:rPr/></w:rPrChange></w:rPr><w:t>styled</w:t></w:r>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
                <w:p>
                  <w:commentRangeStart w:id="2"/>
                  <w:r><w:t>Clean second paragraph</w:t></w:r>
                  <w:commentRangeEnd w:id="2"/>
                  <w:r><w:commentReference w:id="2"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>First note</w:t></w:r></w:p></w:comment>
              <w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>Second note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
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
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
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
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn assert_all_markup_page(
    page: &crate::PageDisplayList,
    sem: &crate::PagePdfSemantics,
    margin_x_limit: f64,
    alice_idx: rocx_contracts::AuthorColorIndex,
    bob_idx: rocx_contracts::AuthorColorIndex,
) {
    use crate::{
        DisplayCommand, PagePdfSemantics, StrokeDash, author_markup_color, comment_highlight_fill,
    };

    let alice_color = author_markup_color(alice_idx);
    let bob_color = author_markup_color(bob_idx);
    let cmds = &page.commands;

    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color == alice_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color == bob_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Solid, .. }
            if *color == alice_color || *color == bob_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Double, .. }
            if *color == alice_color
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Dotted, .. }
            if *color == bob_color
    )));

    assert!(!sem.change_bar_rects.is_empty());
    assert!(
        sem.change_bar_rects.iter().all(|r| {
            (r.width() - 2.0).abs() < 1e-6 && r.x1 <= margin_x_limit && r.height() > 0.0
        })
    );
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { rect, .. } if sem.change_bar_rects.contains(rect)
    )));

    let active_hl = comment_highlight_fill(alice_idx, true);
    let inactive_hl = comment_highlight_fill(bob_idx, false);
    assert!(active_hl.a > inactive_hl.a);
    let first_glyph_idx = cmds
        .iter()
        .position(|c| {
            matches!(
                c,
                DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
            )
        })
        .expect("glyph command");
    let active_hl_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == active_hl))
        .expect("active comment highlight FillRect");
    let inactive_hl_idx = cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::FillRect { color, .. } if *color == inactive_hl))
        .expect("inactive comment highlight FillRect");
    assert!(active_hl_idx < first_glyph_idx);
    assert!(inactive_hl_idx < first_glyph_idx);
    assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "1"));
    assert!(sem.comment_anchors.iter().any(|a| a.comment_id == "2"));

    let sem_json = serde_json::to_string(sem).expect("serialize PagePdfSemantics");
    let decoded_sem: PagePdfSemantics =
        serde_json::from_str(&sem_json).expect("deserialize PagePdfSemantics");
    assert_eq!(decoded_sem.comment_anchors, sem.comment_anchors);
    assert_eq!(decoded_sem.change_bar_rects, sem.change_bar_rects);
}

fn assert_simple_and_suppressed_modes(
    pkg: &rocx_store::OoxmlPackage,
    fonts: &rocx_fonts::FontRegistry,
    all_layout: &rocx_layout::DocumentLayout,
    simple_layout: &rocx_layout::DocumentLayout,
    no_layout: &rocx_layout::DocumentLayout,
    orig_layout: &rocx_layout::DocumentLayout,
) {
    use rocx_contracts::{AuthorColorIndex, MarkupViewMode};

    use crate::{
        DisplayCommand, Rgba8, author_markup_color, comment_highlight_fill,
        paint_document_layout_with_semantics,
    };

    let alice_idx = all_layout.pages[0].author_colors["Alice"];
    let bob_idx = all_layout.pages[0].author_colors["Bob"];
    let alice_color = author_markup_color(alice_idx);
    let bob_color = author_markup_color(bob_idx);
    let active_hl = comment_highlight_fill(alice_idx, true);
    let inactive_hl = comment_highlight_fill(bob_idx, false);

    let simple_opts = super::PaintOptions {
        markup_mode: MarkupViewMode::SimpleMarkup,
        show_comment_highlights: false,
        active_comment_id: None,
        ..super::PaintOptions::default()
    };
    let (simple_pages, simple_sems) =
        paint_document_layout_with_semantics(simple_layout, pkg, fonts, &simple_opts)
            .expect("paint simple markup");
    let simple_cmds = &simple_pages[0].commands;
    assert!(!simple_sems[0].change_bar_rects.is_empty());
    assert!(!simple_sems[0].comment_anchors.is_empty());
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, .. }
            if *color == alice_color || *color == bob_color
    )));
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. }
            if *color != Rgba8::BLACK
    )));
    assert!(!simple_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { color, .. } if *color == active_hl || *color == inactive_hl
    )));

    for (layout, mode) in [
        (no_layout, MarkupViewMode::NoMarkup),
        (orig_layout, MarkupViewMode::Original),
        (all_layout, MarkupViewMode::NoMarkup),
        (all_layout, MarkupViewMode::Original),
    ] {
        let opts = super::PaintOptions {
            markup_mode: mode,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..super::PaintOptions::default()
        };
        let (pages, sems) = paint_document_layout_with_semantics(layout, pkg, fonts, &opts)
            .expect("paint suppressed markup mode");
        assert!(sems[0].change_bar_rects.is_empty());
        assert!(sems[0].comment_anchors.is_empty());
        assert!(!pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::FillRect { color, .. }
                if *color == alice_color
                    || *color == bob_color
                    || *color == active_hl
                    || *color == inactive_hl
        )));
        assert!(!pages[0].commands.iter().any(|c| matches!(
            c,
            DisplayCommand::DrawGlyphRun { color, .. }
                | DisplayCommand::DrawGlyphRunStyled { color, .. }
                if *color != Rgba8::BLACK
        )));
    }

    assert_eq!(
        author_markup_color(AuthorColorIndex(8)),
        author_markup_color(AuthorColorIndex(0))
    );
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

    let all_opts = super::PaintOptions {
        markup_mode: MarkupViewMode::AllMarkup,
        show_comment_highlights: true,
        active_comment_id: Some("1".to_owned()),
        ..super::PaintOptions::default()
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

    let all_no_active = super::PaintOptions {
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

    let all_no_hl = super::PaintOptions {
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
        &super::PaintOptions::default(),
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
        super::PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..super::PaintOptions::default()
        },
        super::PaintOptions::default(),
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
                        if *color == super::FORMATTING_MARK_RGBA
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
    super::emit_formatting_mark(&nan_mark, Some((72.0, 540.0)), &mut synthetic);
    assert!(synthetic.commands.is_empty());

    let page_mark = FormattingMarkBox {
        kind: FormattingMarkKind::PageBreak,
        x_pt: 72.0,
        baseline_y_pt: 120.0,
        font_size_pt: 11.0,
        advance_pt: 0.0,
    };
    super::emit_formatting_mark(&page_mark, None, &mut synthetic);
    assert_eq!(count_mark_cmds(&synthetic.commands), 1);

    let sec_mark = FormattingMarkBox {
        kind: FormattingMarkKind::SectionBreak,
        ..page_mark
    };
    super::emit_formatting_mark(&sec_mark, Some((72.0, 540.0)), &mut synthetic);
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

    use super::adapt_color_for_dark_canvas;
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
    use super::{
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

#[test]
fn visual_aids_emit_gridlines_baseline_boundaries_and_strip_in_print_preview() {
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
    };

    assert_eq!(
        PaintOptions::default().visual_aids,
        VisualAidPaintConfig::default()
    );
    assert!(!VisualAidPaintConfig::default().show_gridlines);
    assert!(!VisualAidPaintConfig::default().show_baseline_grid);
    assert!(!VisualAidPaintConfig::default().show_text_boundaries);
    assert!(!VisualAidPaintConfig::default().show_table_boundaries);
    assert!(!VisualAidPaintConfig::default().show_break_labels);

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>First page text</w:t></w:r></w:p>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
                <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                <w:p><w:r><w:t>Second page text</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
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
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let default_pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    assert!(!default_pages[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePath { .. } | DisplayCommand::StrokePathStyled { .. }
    )));

    let aid_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_gridlines: true,
            grid_spacing_pt: 36.0,
            show_baseline_grid: true,
            baseline_step_pt: 18.0,
            show_text_boundaries: true,
            show_table_boundaries: true,
            show_break_labels: true,
            show_style_spotlight: false,
            show_language_tags: false,
        },
        ..PaintOptions::default()
    };
    let aid_pages = paint_document_layout(&layout, &pkg, &fonts, &aid_opts).unwrap();
    let p0 = &aid_pages[0].commands;
    let first_glyph_ix = p0
        .iter()
        .position(|c| {
            matches!(
                c,
                DisplayCommand::DrawGlyphRun { .. } | DisplayCommand::DrawGlyphRunStyled { .. }
            )
        })
        .expect("body text glyphs");
    assert!(
        p0[..first_glyph_ix]
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePath { .. })),
        "gridlines / baseline grid / crop ticks must be painted behind body text"
    );
    assert!(
        p0[..first_glyph_ix].iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Dashed,
                ..
            }
        )),
        "text boundaries must emit dashed column/margin rules behind body text"
    );
    assert!(
        p0[..first_glyph_ix].iter().any(|c| matches!(
            c,
            DisplayCommand::StrokePathStyled {
                dash: StrokeDash::Dotted,
                ..
            }
        )),
        "borderless table cells must emit dotted gridlines behind body text"
    );
    assert!(p0.len() > default_pages[0].commands.len());
    assert!(
        p0[first_glyph_ix..].iter().any(|c| matches!(
            c,
            DisplayCommand::StrokeRect { .. } | DisplayCommand::StrokePathStyled { .. }
        )),
        "break labels must emit compact label pill / rule at page break"
    );
}

#[test]
fn visual_aids_adapt_dark_canvas_skip_outline_bound_spacing_and_respect_bordered_tables() {
    use rocx_contracts::{DocumentViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tblPr>
                    <w:tblBorders>
                      <w:top w:val="single" w:sz="4" w:color="000000"/>
                      <w:left w:val="single" w:sz="4" w:color="000000"/>
                      <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                      <w:right w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                  </w:tblPr>
                  <w:tblGrid><w:gridCol w:w="2880"/></w:tblGrid>
                  <w:tr><w:tc><w:p><w:r><w:t>Bordered</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:br w:type="column"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/></w:sectPr></w:pPr><w:r><w:t>Sec</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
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
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let print_layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let mut outline_layout = print_layout.clone();
    outline_layout.view_mode = DocumentViewMode::Outline;

    let adversarial_aids = VisualAidPaintConfig {
        show_gridlines: true,
        grid_spacing_pt: f32::NAN,
        show_baseline_grid: true,
        baseline_step_pt: 0.1,
        show_text_boundaries: true,
        show_table_boundaries: true,
        show_break_labels: true,
        show_style_spotlight: false,
        show_language_tags: false,
    };
    let light_opts = PaintOptions {
        visual_aids: adversarial_aids,
        ..PaintOptions::default()
    };
    let dark_opts = PaintOptions {
        dark_canvas: true,
        visual_aids: adversarial_aids,
        ..PaintOptions::default()
    };

    // Outline skips all visual aids (identical to default options in Outline).
    let outline_aids = paint_document_layout(&outline_layout, &pkg, &fonts, &light_opts).unwrap();
    let outline_plain =
        paint_document_layout(&outline_layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    assert_eq!(
        outline_aids[0].content_hash(),
        outline_plain[0].content_hash()
    );

    // Bordered table emits zero dotted table boundary lines.
    let light_pages = paint_document_layout(&print_layout, &pkg, &fonts, &light_opts).unwrap();
    assert!(!light_pages[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled {
            dash: StrokeDash::Dotted,
            ..
        }
    )));

    // Dark canvas adapts visual-aid stroke/pill colors compared to light canvas.
    let dark_pages = paint_document_layout(&print_layout, &pkg, &fonts, &dark_opts).unwrap();
    assert_ne!(light_pages[0].content_hash(), dark_pages[0].content_hash());

    // WebLayout / Draft continuous sheets paint visual aids safely without stalling.
    let web_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            view_mode: DocumentViewMode::WebLayout,
            ..LayoutOptions::default()
        },
    )
    .unwrap();
    let web_pages = paint_document_layout(&web_layout, &pkg, &fonts, &light_opts).unwrap();
    assert!(!web_pages[0].commands.is_empty());
}

#[test]
fn multi_column_print_layout_without_section_break_emits_zero_section_break_labels() {
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout};

    let make_pkg = |doc_xml: String| {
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
        .unwrap();
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    };

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    // 1) Normal 2-column PrintLayout page without any section break.
    let mut body_paras = String::new();
    for i in 0..70 {
        body_paras.push_str(&format!("<w:p><w:r><w:t>Line {i}</w:t></w:r></w:p>"));
    }
    let two_col_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr></w:body></w:document>"#
    );
    let two_col_pkg = make_pkg(two_col_doc);
    let two_col_layout =
        layout_document_full(&two_col_pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    assert!(
        two_col_layout.pages[0].columns.len() >= 2,
        "expected side-by-side columns on page 0"
    );
    assert_eq!(two_col_layout.pages[0].columns[1].column_index, 1);

    let break_only_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_break_labels: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let two_col_pages =
        paint_document_layout(&two_col_layout, &two_col_pkg, &fonts, &break_only_opts).unwrap();
    let pill_count_no_break = two_col_pages[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        .count();
    assert_eq!(
        pill_count_no_break, 0,
        "side-by-side columns without a section break must emit zero break label pills"
    );

    // 2) 2-column band followed by a continuous section break into a single-column band below.
    let sec_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Col 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Col 2</w:t></w:r></w:p>
                <w:p>
                  <w:pPr><w:sectPr><w:cols w:num="2" w:space="720"/></w:sectPr></w:pPr>
                  <w:r><w:t>End band 1</w:t></w:r>
                </w:p>
                <w:p><w:r><w:t>Band 2</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let sec_pkg = make_pkg(sec_doc);
    let sec_layout =
        layout_document_full(&sec_pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let sec_pages = paint_document_layout(&sec_layout, &sec_pkg, &fonts, &break_only_opts).unwrap();
    let pill_count_with_sec = sec_pages[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokeRect { .. }))
        .count();
    assert_eq!(
        pill_count_with_sec, 1,
        "continuous section transition between bands must emit exactly one Section Break label pill"
    );
}

#[test]
fn style_spotlight_emits_deterministic_margin_tags_and_strips_in_pdf_and_print_preview() {
    use std::sync::Arc;

    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, VisualAidPaintConfig, paint_document_layout,
        style_spotlight_color,
    };

    assert!(!VisualAidPaintConfig::default().show_style_spotlight);
    assert!(!PaintOptions::default().visual_aids.show_style_spotlight);

    let c_normal_a = style_spotlight_color("Normal");
    let c_normal_b = style_spotlight_color("Normal");
    let c_h1 = style_spotlight_color("Heading1");
    let c_custom = style_spotlight_color("CalloutBox");
    assert_eq!(c_normal_a, c_normal_b);
    assert_ne!(c_normal_a, c_h1);
    assert_ne!(c_h1, c_custom);

    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="CalloutBox"><w:name w:val="Callout Box"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title Heading</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>Clean normal paragraph.</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="CalloutBox"/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Overridden callout paragraph.</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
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
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let default_pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    let spot_opts = PaintOptions {
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let spot_pages = paint_document_layout(&layout, &pkg, &fonts, &spot_opts).unwrap();
    let spot_pages_2 = paint_document_layout(&layout, &pkg, &fonts, &spot_opts).unwrap();

    assert_eq!(
        spot_pages[0].content_hash(),
        spot_pages_2[0].content_hash(),
        "Style Spotlight display list must be deterministic"
    );
    assert_ne!(
        default_pages[0].content_hash(),
        spot_pages[0].content_hash(),
        "Style Spotlight must add overlay primitives relative to PaintOptions::default()"
    );

    let extra_fills = spot_pages[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillRect { .. }))
        .count()
        .saturating_sub(
            default_pages[0]
                .commands
                .iter()
                .filter(|c| matches!(c, DisplayCommand::FillRect { .. }))
                .count(),
        );
    assert!(
        extra_fills >= 6,
        "expected left-margin accent bars and tag pills for 3 paragraphs, got {extra_fills}"
    );

    let dotted_override_strokes = spot_pages[0]
        .commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::StrokePathStyled {
                    dash: crate::StrokeDash::Dotted,
                    ..
                }
            )
        })
        .count();
    assert!(
        dotted_override_strokes >= 1,
        "expected dotted direct-formatting indicator for overridden paragraph"
    );
}

#[test]
fn style_spotlight_handles_dark_canvas_tables_empty_paras_and_outline_suppression() {
    use std::sync::Arc;

    use rocx_contracts::{DocumentViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use crate::{
        DisplayCommand, PaintOptions, StrokeDash, VisualAidPaintConfig, paint_document_layout,
    };

    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:rPr><w:lang w:val="en-US"/></w:rPr><w:t>Language only</w:t></w:r></w:p>
                <w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell text</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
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
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let dark_spot_opts = PaintOptions {
        dark_canvas: true,
        visual_aids: VisualAidPaintConfig {
            show_style_spotlight: true,
            ..VisualAidPaintConfig::default()
        },
        ..PaintOptions::default()
    };
    let dark_base_opts = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };
    let dark_spot = paint_document_layout(&layout, &pkg, &fonts, &dark_spot_opts).unwrap();
    let dark_base = paint_document_layout(&layout, &pkg, &fonts, &dark_base_opts).unwrap();
    assert_ne!(dark_spot[0].content_hash(), dark_base[0].content_hash());
    // Only the empty paragraph with <w:pPr><w:rPr><w:b/></w:rPr></w:pPr> should emit a dotted stroke;
    // the <w:lang w:val="en-US"/> run must NOT be flagged as direct formatting.
    let dotted_count = dark_spot[0]
        .commands
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::StrokePathStyled {
                    dash: StrokeDash::Dotted,
                    ..
                }
            )
        })
        .count();
    assert_eq!(dotted_count, 1);

    let mut outline_layout = layout;
    outline_layout.view_mode = DocumentViewMode::Outline;
    let outline_spot =
        paint_document_layout(&outline_layout, &pkg, &fonts, &dark_spot_opts).unwrap();
    let outline_base =
        paint_document_layout(&outline_layout, &pkg, &fonts, &dark_base_opts).unwrap();
    assert_eq!(
        outline_spot[0].content_hash(),
        outline_base[0].content_hash(),
        "Style Spotlight must be suppressed in Outline view"
    );
}

#[test]
fn variable_glyph_run_painter_helper_emits_and_adapts_dark_ink() {
    use crate::{DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8};

    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    let wght = rocx_contracts::FontVariationCoord::new(*b"wght", 700.0).unwrap();
    let dark_adapted = super::adapt_color_for_dark_canvas(Rgba8::BLACK, true);
    let glyphs = vec![PositionedGlyph {
        glyph_id: 1,
        x: 72.0,
        y: 100.0,
    }];
    super::push_glyph_run(
        123,
        12.0,
        dark_adapted,
        0,
        &[wght],
        glyphs.clone(),
        &mut page,
    );
    match &page.commands[0] {
        DisplayCommand::DrawGlyphRunVariable(run) => {
            assert_eq!(run.font_key, 123);
            assert_eq!(run.variations, vec![(u32::from_be_bytes(*b"wght"), 700.0)]);
            assert!(run.color.r >= 200 && run.color.g >= 200 && run.color.b >= 200);
            assert_eq!(run.glyphs, glyphs);
        }
        other => panic!("expected DrawGlyphRunVariable, got {other:?}"),
    }
}

#[test]
fn paint_run_emits_variable_glyph_run_for_variation_coords() {
    use crate::{DisplayCommand, PageDisplayList, PaintOptions};
    use rocx_contracts::{DocumentViewMode, FontVariationCoord, NodeId};
    use rocx_fonts::{FontKey, GlyphSynthesis};
    use rocx_layout::{
        GlyphPositionSlot, PositionedRun, PositionedRunKind, RgbColor, UnderlineStyle,
        VerticalAlign,
    };
    use std::sync::Arc;

    let pkg = rocx_store::OoxmlPackage::new_blank();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let opts = PaintOptions::default();
    let mut ctx = super::PaintCtx {
        pkg: &pkg,
        fonts: &fonts,
        options: &opts,
        view_mode: DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: std::collections::BTreeMap::new(),
        filtered_raster_cache: std::collections::BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: std::collections::BTreeMap::new(),
        language_tag: super::LanguageTagPaintState::default(),
        line_number_color: crate::Rgba8::rgb(0x66, 0x66, 0x66),
        active_text_warp: None,
    };
    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
    let run = PositionedRun {
        part_id: pkg.main_part_id().clone(),
        paragraph_id: NodeId(1),
        utf16_start: 0,
        utf16_len: 1,
        is_rtl: false,
        x_pt: 72.0,
        baseline_y_pt: 100.0,
        width_pt: 10.0,
        ascent_pt: 8.0,
        descent_pt: 2.0,
        font_key: FontKey(7),
        font_size_pt: 14.0,
        synthesis: GlyphSynthesis::default(),
        color: RgbColor::new(0, 0, 0),
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from([GlyphPositionSlot {
            glyph_id: 42,
            cluster_utf16: 0,
            x_pt: 72.0,
            y_pt: 100.0,
            advance_pt: 8.0,
            utf16_len: 1,
        }]),
        extras: rocx_layout::PositionedRunExtras::pack(
            Some(Arc::new(vec![
                FontVariationCoord::new(*b"wght", 625.0).unwrap(),
            ])),
            None,
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: rocx_layout::LegacyTextEffects::default(),
    };
    super::paint_run(&mut ctx, &run, 0, &mut page);
    assert!(matches!(
        page.commands.as_slice(),
        [DisplayCommand::DrawGlyphRunVariable(var_run)]
            if var_run.variations == vec![(u32::from_be_bytes(*b"wght"), 625.0)]
    ));
}

#[test]
fn line_numbers_paint_and_command_round_trip() {
    use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout_with_semantics};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, PositionedLineNumber, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body text line</w:t></w:r></w:p>
                <w:sectPr><w:lnNumType w:countBy="1" w:start="1" w:restart="newPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles_default = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles_default.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let fonts = std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(std::sync::Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let ln: &PositionedLineNumber = &layout.pages[0].line_numbers[0];
    assert_eq!(ln.number, 1);

    let (light_pages, _) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .unwrap();
    let muted = Rgba8::rgb(0x66, 0x66, 0x66);
    assert!(light_pages[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::DrawGlyphRun { color, size_pt, glyphs, .. }
            if *color == muted && (*size_pt - 9.0).abs() < 0.01 && !glyphs.is_empty()
    )));

    let dark_opts = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };
    let (dark_pages, _) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &dark_opts).unwrap();
    let adapted = super::adapt_color_for_dark_canvas(muted, true);
    assert!(dark_pages[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::DrawGlyphRun { color, .. } if *color == adapted
    )));
}

#[test]
fn subdocument_card_paints_crisp_border_and_link_label_in_light_and_dark_modes() {
    use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, LifecycleOp,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES,
        TransactionOptions, TreePackageStore, WML_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Master Intro</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreePackageStore::new(pkg);
    store
        .apply_lifecycle_op(
            &LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: "chapters/ch1.docx".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .unwrap();

    let fonts = std::sync::Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(std::sync::Arc::clone(&fonts));
    let layout =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default()).unwrap();

    let (light_pages, _) = paint_document_layout_with_semantics(
        &layout,
        store.package(),
        &fonts,
        &PaintOptions::default(),
    )
    .unwrap();
    assert!(light_pages[0]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, DisplayCommand::StrokeRect { width_pt, .. } if (*width_pt - 0.75).abs() < 0.01)));
    assert!(light_pages[0].commands.iter().any(
        |cmd| matches!(cmd, DisplayCommand::DrawGlyphRun { glyphs, .. } if !glyphs.is_empty())
    ));

    let dark_opts = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };
    let (dark_pages, _) =
        paint_document_layout_with_semantics(&layout, store.package(), &fonts, &dark_opts).unwrap();
    assert_ne!(light_pages[0].content_hash(), dark_pages[0].content_hash());
}

#[test]
fn locked_subdocument_card_formats_locked_label_and_distinct_light_dark_accents() {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use crate::{DisplayCommand, PaintOptions, Rgba8, paint_document_layout_with_semantics};
    use rocx_contracts::{NodeId, PartId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, SubDocumentBox, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
        RELS_NS, WML_NS, write_zip_deterministic,
    };

    let part_id = PartId::new("word/document.xml").unwrap();
    let unlocked_box = SubDocumentBox {
        part_id: part_id.clone(),
        node_id: NodeId(10),
        rel_id: "rId5".to_owned(),
        target_path: "chapters/ch1.docx".to_owned(),
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 106.0),
        locked: false,
    };
    assert_eq!(
        super::format_subdocument_card_label(&unlocked_box),
        "Subdocument: chapters/ch1.docx [rId5]"
    );
    let locked_box = SubDocumentBox {
        locked: true,
        ..unlocked_box
    };
    assert_eq!(
        super::format_subdocument_card_label(&locked_box),
        "Subdocument (Locked): chapters/ch1.docx [rId5]"
    );

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId5" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:subDoc r:id="rId5"/></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let unlocked_layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let locked_opts = LayoutOptions {
        locked_subdoc_rel_ids: BTreeSet::from(["rId5".to_owned()]),
        ..LayoutOptions::default()
    };
    let locked_layout = layout_document_full(&pkg, &measurer, None, &locked_opts).unwrap();

    let (light_unlocked, _) = paint_document_layout_with_semantics(
        &unlocked_layout,
        &pkg,
        &fonts,
        &PaintOptions::default(),
    )
    .unwrap();
    let (light_locked, _) = paint_document_layout_with_semantics(
        &locked_layout,
        &pkg,
        &fonts,
        &PaintOptions::default(),
    )
    .unwrap();
    assert_ne!(
        light_unlocked[0].content_hash(),
        light_locked[0].content_hash()
    );
    assert!(light_locked[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::StrokeRect { color, width_pt, .. }
            if *color == Rgba8::rgba(217, 155, 56, 220) && (*width_pt - 0.75).abs() < 0.01
    )));

    let dark_opts = PaintOptions {
        dark_canvas: true,
        ..PaintOptions::default()
    };
    let (dark_unlocked, _) =
        paint_document_layout_with_semantics(&unlocked_layout, &pkg, &fonts, &dark_opts).unwrap();
    let (dark_locked, _) =
        paint_document_layout_with_semantics(&locked_layout, &pkg, &fonts, &dark_opts).unwrap();
    assert_ne!(
        dark_unlocked[0].content_hash(),
        dark_locked[0].content_hash()
    );
    assert_ne!(
        light_locked[0].content_hash(),
        dark_locked[0].content_hash()
    );
    assert!(dark_locked[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::StrokeRect { color, width_pt, .. }
            if *color == Rgba8::rgba(217, 166, 78, 220) && (*width_pt - 0.75).abs() < 0.01
    )));
}

#[test]
fn paint_embedded_drawing_effects_and_filtered_cache_work_deterministically() {
    use std::sync::Arc;

    use rocx_contracts::{DocumentViewMode, ImageColorMode, ImageEffectsSpec, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{
        BlockBox, CropRectFraction, DrawingBox, InlineSpacerKind, LayoutOptions,
        layout_document_full,
    };
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, TransactionOptions,
        TreeDocOp, TreeDocumentStore, WML_NS, write_zip_deterministic,
    };

    use crate::{DisplayCommand, PageDisplayList, PaintOptions, paint_document_layout};

    let mut rgba_img = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::new(4, 4);
    for (x, y, px) in rgba_img.enumerate_pixels_mut() {
        *px = image::Rgba([200, (x * 40) as u8, (y * 50) as u8, 220]);
    }
    let mut png_cur = std::io::Cursor::new(Vec::new());
    rgba_img
        .write_to(&mut png_cur, image::ImageFormat::Png)
        .expect("encode png");
    let png_bytes = png_cur.into_inner();

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Pic</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let mut store = TreeDocumentStore::new(pkg);
    let pid = store.index().paragraphs()[0];
    let ins = store
        .transact([TreeDocOp::InsertDrawing {
            paragraph_id: pid,
            offset: 3,
            width_emu: 914_400,
            height_emu: 914_400,
            content_type: "image/png".to_owned(),
            bytes: png_bytes,
            name: "FxPic".to_owned(),
            alt_text: None,
            anchor: None,
        }])
        .unwrap();
    let drawing_id = *ins.created_nodes.last().unwrap();

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout_base =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default()).unwrap();
    let pages_base = paint_document_layout(
        &layout_base,
        store.package(),
        &fonts,
        &PaintOptions::default(),
    )
    .unwrap();

    let sepia = ImageEffectsSpec {
        color_mode: ImageColorMode::Sepia,
        brightness: 10,
        ..ImageEffectsSpec::default()
    };
    store
        .transact_with(TransactionOptions::interactive(), |tx| {
            tx.apply(&TreeDocOp::SetDrawingEffects {
                drawing_id,
                effects: sepia,
            })
        })
        .unwrap();
    let layout_fx =
        layout_document_full(store.package(), &measurer, None, &LayoutOptions::default()).unwrap();
    let pages_fx = paint_document_layout(
        &layout_fx,
        store.package(),
        &fonts,
        &PaintOptions::default(),
    )
    .unwrap();
    assert_ne!(pages_base[0].content_hash(), pages_fx[0].content_hash());

    // Direct PaintCtx::filtered_raster_cache verification: first paint populates cache,
    // repeated paint reuses exact cached Arc<RasterImageData>, different effect gets distinct entry.
    let mut drawing_box = DrawingBox {
        node_id: drawing_id,
        part_id: store.package().main_part_id().clone(),
        embed_rel_id: None,
        rect: kurbo::Rect::new(0.0, 0.0, 72.0, 72.0),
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
        image_effects: Some(Box::new(sepia)),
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
    let rel_id = layout_fx.pages[0]
        .columns
        .iter()
        .flat_map(|col| col.blocks.iter())
        .filter_map(|blk| match blk {
            BlockBox::Paragraph(p) => Some(p),
            _ => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.spacers.iter())
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => db.embed_rel_id.as_deref(),
            _ => None,
        })
        .unwrap()
        .to_owned();

    let opts = PaintOptions::default();
    let mut ctx = super::PaintCtx {
        pkg: store.package(),
        fonts: &fonts,
        options: &opts,
        view_mode: DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: std::collections::BTreeMap::new(),
        filtered_raster_cache: std::collections::BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: std::collections::BTreeMap::new(),
        language_tag: super::LanguageTagPaintState::default(),
        line_number_color: crate::Rgba8::BLACK,
        active_text_warp: None,
    };
    let mut list1 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list1).unwrap();
    assert_eq!(ctx.filtered_raster_cache.len(), 1);

    let mut list2 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list2).unwrap();
    assert_eq!(ctx.filtered_raster_cache.len(), 1);
    let extract_raster = |list: &PageDisplayList| {
        list.commands
            .iter()
            .find_map(|c| match c {
                DisplayCommand::DrawImage { image, .. } => Some(Arc::clone(image)),
                _ => None,
            })
            .expect("DrawImage emitted")
    };
    assert!(Arc::ptr_eq(
        &extract_raster(&list1),
        &extract_raster(&list2)
    ));

    drawing_box.image_effects = Some(Box::new(ImageEffectsSpec {
        color_mode: ImageColorMode::Invert,
        ..ImageEffectsSpec::default()
    }));
    let mut list3 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list3).unwrap();
    assert_eq!(ctx.filtered_raster_cache.len(), 2);
    assert!(!Arc::ptr_eq(
        &extract_raster(&list1),
        &extract_raster(&list3)
    ));
}

#[test]
fn paint_shape_stroke_dash_patterns() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use kurbo::Shape;
    use rocx_contracts::{DocumentViewMode, NodeId, ResourceLimits, ShapeStrokeDash};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_layout::{CropRectFraction, DrawingBox, RgbColor};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };

    use super::PaintOptions;
    use crate::{DisplayCommand, PageDisplayList, StrokeDash};

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let opts = PaintOptions::default();
    let mut ctx = super::PaintCtx {
        pkg: &pkg,
        fonts: &fonts,
        options: &opts,
        view_mode: DocumentViewMode::PrintLayout,
        page_background: None,
        media_cache: BTreeMap::new(),
        filtered_raster_cache: BTreeMap::new(),
        semantics: None,
        diagnostics: None,
        style_spotlight_indices: BTreeMap::new(),
        language_tag: super::LanguageTagPaintState::default(),
        line_number_color: crate::Rgba8::BLACK,
        active_text_warp: None,
    };
    let rect = kurbo::Rect::new(10.0, 20.0, 110.0, 70.0);
    let base = DrawingBox {
        node_id: NodeId(77),
        part_id: pkg.main_part_id().clone(),
        embed_rel_id: None,
        rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: Some(rect.to_path(0.25)),
        fill_color: None,
        stroke_color: Some(RgbColor::new(0x11, 0x22, 0x33)),
        stroke_width_pt: 2.0,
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

    let mut list_solid = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_drawing_box(&mut ctx, &base, 0, &mut list_solid).unwrap();
    assert!(matches!(
        list_solid.commands.as_slice(),
        [DisplayCommand::StrokePath { .. }]
    ));

    for (dash, expected) in [
        (ShapeStrokeDash::Dash, StrokeDash::Dashed),
        (ShapeStrokeDash::Dot, StrokeDash::Dotted),
        (ShapeStrokeDash::DashDot, StrokeDash::DashDot),
    ] {
        let mut db = base.clone();
        db.stroke_dash = dash;
        let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        super::paint_drawing_box(&mut ctx, &db, 0, &mut list).unwrap();
        assert!(matches!(
            list.commands.as_slice(),
            [DisplayCommand::StrokePathStyled { dash: d, .. }] if *d == expected
        ));
    }
}

#[test]
fn smartart_all_six_layouts_synthesize_and_paint_deterministically() {
    use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
    use rocx_layout::{
        DiagramShapeBox, LayoutOptions, ThemeCatalog, layout_document_full,
        smartart::synthesize_smartart_shapes,
    };
    use rocx_store::{
        OoxmlPackage, SmartArtNode, SmartArtNodeRole, SmartArtSpec, TreeDocOp, TreeDocumentStore,
    };

    use super::{PaintOptions, paint_diagram_shapes_preview, paint_document_layout};
    use crate::DisplayCommand;

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = BorrowedTextMeasurer::new(&fonts);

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
        let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
        let p0 = store.index().paragraphs()[0];
        let spec = SmartArtSpec {
            layout: layout_kind,
            palette,
            width_emu: 3_657_600,
            height_emu: 2_286_000,
            nodes: vec![
                SmartArtNode {
                    id: "s1".to_owned(),
                    label: "Input".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: vec![SmartArtNode {
                        id: "s1a".to_owned(),
                        label: "Detail".to_owned(),
                        role: SmartArtNodeRole::Assistant,
                        children: Vec::new(),
                    }],
                },
                SmartArtNode {
                    id: "s2".to_owned(),
                    label: "Process".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "s3".to_owned(),
                    label: "Output".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        };
        store
            .transact([TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: spec.clone(),
                anchor: None,
            }])
            .expect("insert smartart");
        let pkg = store.snapshot();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let pages_a =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        let pages_b =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
        assert_eq!(pages_a[0].content_hash(), pages_b[0].content_hash());
        assert!(
            pages_a[0].commands.iter().any(|c| matches!(
                c,
                DisplayCommand::FillPath { .. } | DisplayCommand::FillRect { .. }
            )),
            "expected vector fills for {layout_kind:?}"
        );
        assert!(
            pages_a[0]
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. })),
            "expected glyph runs for {layout_kind:?}"
        );

        let dark_pages = paint_document_layout(
            &layout,
            &pkg,
            &fonts,
            &PaintOptions {
                dark_canvas: true,
                ..PaintOptions::default()
            },
        )
        .unwrap();
        assert_ne!(pages_a[0].content_hash(), dark_pages[0].content_hash());

        let direct_shapes: Vec<DiagramShapeBox> = synthesize_smartart_shapes(
            &spec,
            kurbo::Rect::new(0.0, 0.0, 288.0, 180.0),
            &ThemeCatalog::default(),
            Some(&measurer),
            pkg.main_part_id(),
            rocx_contracts::NodeId(0),
        );
        let preview_list =
            paint_diagram_shapes_preview(&direct_shapes, 288.0, 180.0, false).unwrap();
        assert!(!preview_list.commands.is_empty());
    }
}

#[test]
fn smartart_dark_canvas_preserves_contrast_for_monochrome_and_all_palettes() {
    use rocx_contracts::{NodeId, SmartArtColorPalette, SmartArtLayoutKind};
    use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
    use rocx_layout::ThemeCatalog;
    use rocx_layout::smartart::synthesize_smartart_shapes;
    use rocx_store::{SmartArtNode, SmartArtNodeRole, SmartArtSpec};

    use super::{paint_diagram_shapes_preview, relative_luma};
    use crate::DisplayCommand;

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = BorrowedTextMeasurer::new(&fonts);
    let theme = ThemeCatalog::default();
    let part_id = rocx_contracts::PartId::new("word/document.xml").unwrap();
    let nodes: Vec<SmartArtNode> = (1..=6)
        .map(|i| SmartArtNode {
            id: format!("n{i}"),
            label: format!("Node {i}"),
            role: SmartArtNodeRole::Subordinate,
            children: Vec::new(),
        })
        .collect();

    for palette in [
        SmartArtColorPalette::Accent1,
        SmartArtColorPalette::Colorful,
        SmartArtColorPalette::Accent2,
        SmartArtColorPalette::Accent3,
        SmartArtColorPalette::Monochrome,
        SmartArtColorPalette::HighContrast,
    ] {
        let spec = SmartArtSpec {
            layout: SmartArtLayoutKind::BasicBlockList,
            palette,
            width_emu: 3_657_600,
            height_emu: 2_286_000,
            nodes: nodes.clone(),
        };
        let shapes = synthesize_smartart_shapes(
            &spec,
            kurbo::Rect::new(0.0, 0.0, 288.0, 180.0),
            &theme,
            Some(&measurer),
            &part_id,
            NodeId(1),
        );
        for dark_canvas in [false, true] {
            let mut pairs = 0usize;
            for shape in &shapes {
                if shape.fill_color.is_none() || shape.runs.is_empty() {
                    continue;
                }
                let single = paint_diagram_shapes_preview(
                    std::slice::from_ref(shape),
                    288.0,
                    180.0,
                    dark_canvas,
                )
                .unwrap();
                let fill_col = single.commands.iter().rev().find_map(|c| match c {
                    DisplayCommand::FillPath { color, .. }
                    | DisplayCommand::FillRect { color, .. } => Some(*color),
                    _ => None,
                });
                let run_col = single.commands.iter().find_map(|c| match c {
                    DisplayCommand::DrawGlyphRun { color, .. } => Some(*color),
                    _ => None,
                });
                if let (Some(bg), Some(fg)) = (fill_col, run_col) {
                    let diff = (relative_luma(bg) - relative_luma(fg)).abs();
                    assert!(
                        diff >= 0.40,
                        "low contrast ({diff:.3}) in {palette:?} dark={dark_canvas}: bg={bg:?} fg={fg:?}"
                    );
                    pairs += 1;
                }
            }
            assert_eq!(pairs, 6);
        }
    }
}

#[test]
fn smartart_drawing_xml_node_images_resolve_via_drawing_rels_and_predecoded_cache() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_fonts::{BorrowedTextMeasurer, DiscoveryMode, FontRegistry};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING, CONTENT_TYPE_DOCUMENT_MAIN,
        CONTENT_TYPE_RELS, DGM_NS, DRAWINGML_NS, DSP_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, PIC_NS, REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_IMAGE,
        REL_TYPE_OFFICE_DOCUMENT, RELS_NS, WML_NS, WP_NS, write_zip_deterministic,
    };

    use super::{
        FidelityDiagnosticKind, PaintOptions, PredecodedMediaEntry, RasterImageData,
        paint_document_layout_with_diagnostics,
    };
    use crate::DisplayCommand;

    let png_1x1: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/diagrams/data1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DATA}"/>
                <Override PartName="/word/diagrams/drawing1.xml" ContentType="{CONTENT_TYPE_DIAGRAM_DRAWING}"/>
            </Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDm" Type="{REL_TYPE_DIAGRAM_DATA}" Target="diagrams/data1.xml"/></Relationships>"#
    );
    let data_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdDrw" Type="{REL_TYPE_DIAGRAM_DRAWING}" Target="drawing1.xml"/></Relationships>"#
    );
    // Deliberately use rId1 on drawing1.xml.rels (absent from word/_rels/document.xml.rels).
    let drw_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/node_badge.png"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:dgm="{DGM_NS}">
                <w:body>
                    <w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">
                        <wp:extent cx="2743200" cy="1371600"/>
                        <wp:docPr id="1" name="SmartArtImg"/>
                        <a:graphic><a:graphicData uri="{DGM_NS}"><dgm:relIds r:dm="rIdDm"/></a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let data_xml = format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:dsp="{DSP_NS}">
                <dgm:ptLst>
                    <dgm:pt modelId="{{0}}" type="doc"><dgm:prSet loCatId="list"/></dgm:pt>
                    <dgm:pt modelId="{{1}}" type="node"><dgm:t><a:bodyPr/><a:p><a:r><a:t>Photo Card</a:t></a:r></a:p></dgm:t></dgm:pt>
                </dgm:ptLst>
                <dgm:cxnLst><dgm:cxn modelId="{{2}}" type="parOf" srcId="{{0}}" destId="{{1}}" srcOrd="0"/></dgm:cxnLst>
                <dgm:extLst><dgm:ext uri="{DSP_NS}"><dsp:dataModelExt relId="rIdDrw"/></dgm:ext></dgm:extLst>
            </dgm:dataModel>"#
    );
    let drawing_xml = format!(
        r#"<dsp:drawing xmlns:dsp="{DSP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:r="{RELS_NS}" xmlns:pic="{PIC_NS}">
                <dsp:spTree>
                    <dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr>
                    <dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2743200" cy="1371600"/><a:chOff x="0" y="0"/><a:chExt cx="2743200" cy="1371600"/></a:xfrm></dsp:grpSpPr>
                    <dsp:sp>
                        <dsp:nvSpPr><dsp:cNvPr id="1" name="Card"/><dsp:cNvSpPr/></dsp:nvSpPr>
                        <dsp:spPr><a:xfrm><a:off x="914400" y="114300"/><a:ext cx="1600200" cy="1143000"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="2563EB"/></a:solidFill></dsp:spPr>
                        <dsp:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:r><a:rPr sz="1100"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr><a:t>Photo Card</a:t></a:r></a:p></dsp:txBody>
                    </dsp:sp>
                    <pic:pic>
                        <pic:nvPicPr><pic:cNvPr id="2" name="Badge"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill>
                        <pic:spPr><a:xfrm><a:off x="114300" y="228600"/><a:ext cx="685800" cy="685800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>
                    </pic:pic>
                </dsp:spTree>
            </dsp:drawing>"#
    );
    let zip_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/diagrams/_rels/data1.xml.rels".to_owned(),
            data_rels.as_bytes(),
        ),
        (
            "word/diagrams/_rels/drawing1.xml.rels".to_owned(),
            drw_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/diagrams/data1.xml".to_owned(), data_xml.as_bytes()),
        (
            "word/diagrams/drawing1.xml".to_owned(),
            drawing_xml.as_bytes(),
        ),
        ("word/media/node_badge.png".to_owned(), &png_1x1),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).unwrap();
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = BorrowedTextMeasurer::new(&fonts);
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();

    let (pages, _sem, diags) =
        paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &PaintOptions::default())
            .unwrap();
    assert!(
        !diags
            .entries()
            .iter()
            .any(|d| d.kind == FidelityDiagnosticKind::MissingMediaRelationship),
        "unexpected MissingMediaRelationship: {:?}",
        diags.entries()
    );
    let draw_imgs = pages[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::DrawImage { .. }))
        .count();
    assert_eq!(draw_imgs, 1, "expected 1 DrawImage from drawing1.xml.rels");

    // Also confirm strict_predecoded_media mode finds the predecoded image via drawing1.xml.rels.
    let mut predecoded = BTreeMap::new();
    predecoded.insert(
        PartId::new("word/media/node_badge.png").unwrap(),
        PredecodedMediaEntry::Raster {
            raster: Arc::new(RasterImageData {
                id: 1,
                width_px: 1,
                height_px: 1,
                rgba8: Arc::from(vec![255, 0, 0, 255]),
            }),
            dpi: None,
        },
    );
    let strict_opts = PaintOptions {
        predecoded_media: Some(Arc::new(predecoded)),
        strict_predecoded_media: true,
        ..PaintOptions::default()
    };
    let (strict_pages, _strict_sem, strict_diags) =
        paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &strict_opts).unwrap();
    assert!(strict_diags.entries().is_empty());
    assert_eq!(
        strict_pages[0]
            .commands
            .iter()
            .filter(|c| matches!(c, DisplayCommand::DrawImage { .. }))
            .count(),
        1
    );
}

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
    let translucent_fills = preview_tail
        .iter()
        .filter(|c| match c {
            DisplayCommand::FillRect { color, .. } => color.a > 0 && color.a < u8::MAX,
            _ => false,
        })
        .count();
    assert_eq!(
        translucent_fills, 2,
        "expected translucent FillRect overlays in preview mode, got {preview_tail:?}"
    );
    assert!(
        preview_tail
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePath { color, .. } if color.a > 0)),
        "expected hatched StrokePath in preview mode, got {preview_tail:?}"
    );
    assert!(
        preview_tail
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokeRect { color, .. } if color.a > 0)),
        "expected border StrokeRect in preview mode, got {preview_tail:?}"
    );
}

#[test]
fn redaction_overlays_cover_headers_images_and_bound_hatch_paths() {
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

    use super::{MAX_REDACTION_HATCH_LINES, build_redaction_hatch_path};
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

    let huge_hatch = build_redaction_hatch_path(kurbo::Rect::new(0.0, 0.0, 100_000.0, 100_000.0));
    let move_count = huge_hatch
        .elements()
        .iter()
        .filter(|el| matches!(el, kurbo::PathEl::MoveTo(_)))
        .count();
    assert!(
        move_count > 0 && move_count <= MAX_REDACTION_HATCH_LINES,
        "hatch line count {move_count} must stay bounded by {MAX_REDACTION_HATCH_LINES}"
    );
}

#[test]
fn strict_predecoded_media_paints_pretranslated_svg_without_raw_parsing() {
    use std::collections::BTreeMap;

    use rocx_contracts::{PartId, ShapeStrokeDash};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_layout::{CropRectFraction, DrawingBox};

    use super::{PaintCtx, paint_embedded_drawing_media};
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
        language_tag: super::LanguageTagPaintState::default(),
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
        language_tag: super::LanguageTagPaintState::default(),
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
    let full = super::paint_document_layout(&layout, &pkg, &fonts, &opts).expect("full paint");
    let single =
        super::paint_single_page_layout(&layout, 0, &pkg, &fonts, &opts).expect("single paint");
    assert_eq!(single.content_hash(), full[0].content_hash());
    assert_eq!(single, full[0]);
    assert!(super::paint_single_page_layout(&layout, 99, &pkg, &fonts, &opts).is_err());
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
        super::paint_document_layout_with_diagnostics(&layout, &pkg, &fonts, &opts)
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

#[test]
fn paints_custom_note_separator_blocks_and_propagates_paper_tray_id() {
    use crate::{DisplayCommand, PaintOptions, paint_document_layout};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_FOOTNOTES, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Cited text</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:paperSrc w:first="7" w:other="2"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let footnotes = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:t>CustomSepBanner</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Footnote body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    assert_eq!(layout.pages[0].paper_tray_id, Some(7));
    assert!(!layout.pages[0].note_separator_blocks.is_empty());

    let lists =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    assert_eq!(lists[0].paper_tray_id, Some(7));
    let glyph_runs = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
        .count();
    assert!(
        glyph_runs >= 3,
        "body + custom separator + footnote must paint"
    );
}

#[test]
fn vertical_and_rotated_runs_paint_balanced_transforms_decorations_and_links() {
    use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HYPERLINK,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
        write_zip_deterministic,
    };

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p>
                        <w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>縦書日本語</w:t></w:r>
                        <w:hyperlink r:id="rIdLink"><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>VertLink</w:t></w:r></w:hyperlink>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="720"/><w:gridCol w:w="2160"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:tcPr><w:textDirection w:val="btLr"/></w:tcPr><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:p><w:pPr><w:textDirection w:val="lrTbV"/></w:pPr><w:r><w:t>日本語</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/><w:textDirection w:val="tbRl"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let (lists, sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint");

    let pushes = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PushTransform(_)))
        .count();
    let pops = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::PopTransform))
        .count();
    assert!(pushes > 0 && pushes == pops, "pushes={pushes} pops={pops}");

    // Underlined upright Japanese run + rotated Latin + btLr cell must all emit stroke/fill underline ops.
    let link = sems[0]
        .links
        .iter()
        .find(|l| l.target.as_ref() == "https://example.com")
        .expect("vertical hyperlink semantic target");
    assert!(
        link.rect.height() > link.rect.width(),
        "vertical rotated link rect must be taller than wide: {:?}",
        link.rect
    );
}

#[test]
fn multi_glyph_lrtbv_records_per_glyph_semantics_and_short_vertical_tab_leader_rotates() {
    use std::collections::BTreeMap;

    use crate::{DisplayCommand, PaintOptions, paint_document_layout_with_semantics};
    use rocx_contracts::{DocumentViewMode, MarkupFilter, MarkupViewMode, ParagraphComposerMode};
    use rocx_fonts::{FontKey, GlyphSynthesis, VerticalLayoutMode, VerticalRunOrientation};
    use rocx_layout::{
        BlockBox, CompatibilityModeClass, DocumentLayout, GlyphPositionSlot, LineBox, PageLayout,
        ParagraphBox, PositionedRun, PositionedRunKind, RgbColor, SectionColumnBox, TabLeaderBox,
        TabStopLeader, UnderlineStyle, VerticalAlign,
    };
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    // 1. Multi-glyph lrTbV East Asian text ("漢字表示") emits one 1-glyph DrawGlyphRun per glyph
    // and records a matching 1-glyph GlyphRunSemantics for EVERY emitted command.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:textDirection w:val="lrTbV"/></w:pPr><w:r><w:t>漢字表示</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="7200" w:h="7200"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdS" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSet" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) =
        OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT).unwrap();
    let fonts = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let part_id = pkg.main_part_id().clone();
    let para_id = pkg.main_part().root.children[0]
        .as_element()
        .unwrap()
        .children[0]
        .as_element()
        .unwrap()
        .id;

    let run = PositionedRun {
        part_id: part_id.clone(),
        paragraph_id: para_id,
        utf16_start: 0,
        utf16_len: 4,
        is_rtl: false,
        kind: PositionedRunKind::Text,
        font_key: FontKey(1),
        font_size_pt: 12.0,
        x_pt: 72.0,
        baseline_y_pt: 82.0,
        baseline_shift_pt: 0.0,
        width_pt: 48.0,
        ascent_pt: 10.0,
        descent_pt: 3.0,
        color: RgbColor::new(0, 0, 0),
        synthesis: GlyphSynthesis::default(),
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        vertical_align: VerticalAlign::Baseline,
        hyperlink_target: None,
        extras: None,
        revision_decoration: None,
        vertical_orientation: VerticalRunOrientation::RotatedCcw90,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: rocx_layout::LegacyTextEffects::default(),
        glyphs: Arc::from([
            GlyphPositionSlot {
                glyph_id: 1,
                cluster_utf16: 0,
                x_pt: 72.0,
                y_pt: 82.0,
                advance_pt: 12.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 2,
                cluster_utf16: 1,
                x_pt: 84.0,
                y_pt: 82.0,
                advance_pt: 12.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 3,
                cluster_utf16: 2,
                x_pt: 96.0,
                y_pt: 82.0,
                advance_pt: 12.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 4,
                cluster_utf16: 3,
                x_pt: 108.0,
                y_pt: 82.0,
                advance_pt: 12.0,
                utf16_len: 1,
            },
        ]),
    };
    let vert_line_short_tab = LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(120.0, 30.0, 134.0, 35.0),
        baseline_y_pt: 127.0,
        ascent_pt: 10.0,
        descent_pt: 4.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 0,
        runs: Arc::from([]),
        spacers: Arc::from([]),
        shadings: Arc::from([]),
        inline_borders: Arc::from([]),
        tab_leaders: Arc::from([TabLeaderBox {
            rect: kurbo::Rect::new(120.0, 30.0, 134.0, 35.0),
            baseline_y_pt: 127.0,
            leader: TabStopLeader::Dot,
            leader_char: '.',
            offset_pt: 0.5,
            glyph_count: 2,
            glyph_id: 10,
            font_key: FontKey(1),
            font_size_pt: 10.0,
            advance_pt: 2.0,
            color: RgbColor::new(0, 0, 0),
            synthesis: GlyphSynthesis::default(),
        }]),
        list_bullet_image: None,
        formatting_marks: Arc::from([]),
        proof_squiggles: Arc::from([]),
        language_spans: Arc::from([]),
        has_change_bar: false,
        change_bar_author_color: None,
        vertical_mode: VerticalLayoutMode::VerticalUax50Rl,
    };

    let lrtbv_line = LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(72.0, 72.0, 120.0, 86.0),
        baseline_y_pt: 82.0,
        ascent_pt: 10.0,
        descent_pt: 4.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 4,
        runs: Arc::from([run]),
        spacers: Arc::from([]),
        shadings: Arc::from([]),
        inline_borders: Arc::from([]),
        tab_leaders: Arc::from([]),
        list_bullet_image: None,
        formatting_marks: Arc::from([]),
        proof_squiggles: Arc::from([]),
        language_spans: Arc::from([]),
        has_change_bar: false,
        change_bar_author_color: None,
        vertical_mode: VerticalLayoutMode::HorizontalRotatedCcw,
    };
    let para = ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: para_id,
        style_id: None,
        rect: kurbo::Rect::new(72.0, 72.0, 200.0, 100.0),
        content_rect: kurbo::Rect::new(72.0, 72.0, 200.0, 100.0),
        utf16_len: 4,
        is_rtl: false,
        empty_line_height_pt: 14.0,
        empty_baseline_y_pt: 10.0,
        empty_caret_x_pt: 72.0,
        lines: Arc::from([lrtbv_line, vert_line_short_tab]),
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
        vertical_mode: VerticalLayoutMode::HorizontalRotatedCcw,
        sdt_controls: Arc::from([]),
    };
    let layout = DocumentLayout {
        pages: Arc::from([Arc::new(PageLayout {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: Arc::from("1"),
            section_index: 0,
            section_page_index: 0,
            section_page_count: 1,
            width_pt: 400.0,
            height_pt: 400.0,
            content_rect: kurbo::Rect::new(36.0, 36.0, 364.0, 364.0),
            is_blank_filler: false,
            columns: Arc::from([SectionColumnBox {
                column_index: 0,
                rect: kurbo::Rect::new(36.0, 36.0, 364.0, 364.0),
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
        })]),
        bookmarks: Default::default(),
        section_count: 1,
        style_cache_token: [0; 32],
        compat_mode_class: CompatibilityModeClass::Modern,
        toc_entries: Default::default(),
        caption_entries: Default::default(),
        index_entries: Default::default(),
        cited_tags: Default::default(),
        markup_mode: MarkupViewMode::NoMarkup,
        markup_filter: MarkupFilter::default(),
        view_mode: DocumentViewMode::PrintLayout,
        viewport_width_pt: None,
        paragraph_composer: ParagraphComposerMode::Greedy,
        page_background: None,
        query_index: Default::default(),
        mail_merge_skipped: false,
    };

    let (lists, sems) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint");
    // First 4 DrawGlyphRun commands come from `漢字表示` lrTbV; each must have a 1-glyph run_texts entry.
    let glyph_cmd_indices: Vec<usize> = lists[0]
        .commands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(c, DisplayCommand::DrawGlyphRun { .. }).then_some(i))
        .collect();
    assert_eq!(glyph_cmd_indices.len(), 5);
    for (idx, expected_char) in ["漢", "字", "表", "示"].iter().enumerate() {
        let cmd_i = glyph_cmd_indices[idx];
        let sem = sems[0]
            .run_texts
            .get(&cmd_i)
            .expect("lrTbV per-glyph semantic record");
        assert_eq!(sem.text.as_ref(), *expected_char);
        assert_eq!(
            sem.glyph_byte_ranges.as_ref(),
            std::slice::from_ref(&(0..expected_char.len()))
        );
    }
    // Short vertical tab leader (height 5pt < width 14pt) still pushes rotation transform at x=127.0!
    assert!(lists[0].commands.iter().any(|c| matches!(
        c,
        DisplayCommand::PushTransform(a)
            if (a.as_coeffs()[4] - 127.0).abs() < 1e-6 && a.as_coeffs()[1].abs() > 0.99
    )));
}

#[test]
fn paint_ruby_and_emphasis_marks_horizontal_and_vertical() {
    use crate::{DisplayCommand, PaintOptions, paint_document_layout};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r>
                    <w:ruby>
                      <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                      <w:rt><w:r><w:t>rt</w:t></w:r></w:rt>
                      <w:rubyBase><w:r><w:t>BASE</w:t></w:r></w:rubyBase>
                    </w:ruby>
                  </w:r>
                  <w:r><w:rPr><w:em w:val="dot"/></w:rPr><w:t>AB</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="comma"/></w:rPr><w:t>CD</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="circle"/></w:rPr><w:t>EF</w:t></w:r>
                  <w:r><w:rPr><w:em w:val="underDot"/></w:rPr><w:t>GH</w:t></w:r>
                </w:p>
                <w:p>
                  <w:pPr><w:textDirection w:val="tbRl"/></w:pPr>
                  <w:r><w:rPr><w:em w:val="dot"/></w:rPr><w:t>漢字</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ];
    let zip = write_zip_deterministic(&parts).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let lists = paint_document_layout(&layout, &pkg, fonts.as_ref(), &PaintOptions::default())
        .expect("paint");
    assert_eq!(lists.len(), 1);
    let fill_count = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
        .count();
    let stroke_count = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::StrokePath { .. }))
        .count();
    let glyph_runs = lists[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
        .count();
    // Ruby base + ruby rt + 4 horizontal em runs + vertical em run => >= 7 glyph runs.
    assert!(
        glyph_runs >= 7,
        "expected >=7 DrawGlyphRun commands, got {glyph_runs}"
    );
    // Dot (2) + Comma (2) + UnderDot (2) + Vertical Dot (2) => >= 8 FillPath commands.
    assert!(
        fill_count >= 8,
        "expected >=8 FillPath commands, got {fill_count}"
    );
    // Circle (2) => >= 2 StrokePath commands.
    assert!(
        stroke_count >= 2,
        "expected >=2 StrokePath commands, got {stroke_count}"
    );
}

#[test]
fn ink_strokes_paint_smoothed_round_capped_vector_paths_within_caps() {
    use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
    use rocx_layout::{
        CropRectFraction, DrawingBox, DrawingStyleExtras, InkStroke, MAX_INK_STROKES,
    };

    use crate::{DisplayCommand, PageDisplayList, StrokeCap, StrokeJoin};

    let part_id = PartId::new("word/document.xml").unwrap();
    let mut strokes = vec![
        InkStroke {
            points_pt: vec![(5.0, 5.0), (20.0, 15.0), (40.0, 10.0), (60.0, 25.0)],
            width_pt: 3.0,
            color: RgbColor::new(10, 20, 30),
            alpha: 0.8,
        },
        InkStroke {
            points_pt: vec![(12.0, 12.0)],
            width_pt: 2.0,
            color: RgbColor::new(200, 40, 20),
            alpha: 1.0,
        },
    ];
    // Add extra strokes past MAX_INK_STROKES to verify bounded cap enforcement.
    for _ in 0..(MAX_INK_STROKES + 16) {
        strokes.push(InkStroke {
            points_pt: vec![(0.0, 0.0), (1.0, 1.0)],
            width_pt: 1.0,
            color: RgbColor::new(0, 0, 0),
            alpha: 1.0,
        });
    }
    let drawing = DrawingBox {
        node_id: NodeId(99),
        part_id,
        embed_rel_id: None,
        rect: kurbo::Rect::new(100.0, 120.0, 200.0, 180.0),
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
        style_extras: Some(Arc::new(DrawingStyleExtras {
            ink_strokes: Arc::from(strokes),
            ..DrawingStyleExtras::default()
        })),
    };
    let mut list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_ink_strokes_for_drawing(
        &drawing,
        &drawing.style_extras.as_ref().unwrap().ink_strokes,
        false,
        &mut list,
    );
    assert_eq!(list.commands.len(), MAX_INK_STROKES);
    let DisplayCommand::StrokePathBrush(first) = &list.commands[0] else {
        panic!("expected StrokePathBrush");
    };
    assert_eq!(first.style.cap, StrokeCap::Round);
    assert_eq!(first.style.join, StrokeJoin::Round);
    assert!(
        first
            .path
            .elements()
            .iter()
            .any(|el| matches!(el, kurbo::PathEl::QuadTo(..))),
        "expected smoothed QuadTo segments for multi-point ink stroke"
    );
    let bb = kurbo::Shape::bounding_box(&first.path);
    assert!(bb.x0 >= 100.0 && bb.y0 >= 120.0);

    // Dark canvas adapts dark ink color cleanly.
    let mut dark_list = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::paint_ink_strokes_for_drawing(
        &drawing,
        &drawing.style_extras.as_ref().unwrap().ink_strokes,
        true,
        &mut dark_list,
    );
    let DisplayCommand::StrokePathBrush(dark_first) = &dark_list.commands[0] else {
        panic!("expected StrokePathBrush");
    };
    assert_ne!(dark_first.style.brush, first.style.brush);
}

#[test]
fn paint_diagram_run_rotates_vertical_chart_axis_titles() {
    use super::{PaintOptions, paint_document_layout};
    use crate::DisplayCommand;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_CHART, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdC"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let chart_xml = format!(
        r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}"><c:chart><c:plotArea>
  <c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart>
  <c:lineChart><c:ser><c:idx val="1"/><c:order val="1"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>50</c:v></c:pt><c:pt idx="1"><c:v>75</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="3"/></c:lineChart>
  <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx>
  <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/><c:title><c:tx><c:rich><a:p><a:r><a:t>LeftY</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx>
  <c:valAx><c:axId val="3"/><c:scaling/><c:axPos val="r"/><c:title><c:tx><c:rich><a:p><a:r><a:t>RightY</a:t></a:r></a:p></c:rich></c:tx></c:title></c:valAx>
</c:plotArea></c:chart></c:chartSpace>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdC" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let pages = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();

    let cmds = &pages[0].commands;
    let rotated_glyph_runs = cmds
        .windows(3)
        .filter(|w| {
            matches!(
                w,
                [
                    DisplayCommand::PushTransform(xf),
                    DisplayCommand::DrawGlyphRun { .. },
                    DisplayCommand::PopTransform
                ] if xf.as_coeffs()[1].abs() > 0.9
            )
        })
        .count();
    assert_eq!(
        rotated_glyph_runs, 2,
        "expected -90 and +90 rotated chart axis titles"
    );
}

#[test]
fn task_4_3_math_border_box_strikes_color_and_highlights_paint_deterministically() {
    use super::{PaintOptions, paint_document_layout};
    use crate::{DisplayCommand, Rgba8};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
  <w:body>
    <w:p>
      <m:oMathPara>
        <m:oMath>
          <m:borderBox>
            <m:borderBoxPr>
              <m:hideTop m:val="1"/><m:hideBot m:val="1"/>
              <m:hideLeft m:val="1"/><m:hideRight m:val="1"/>
              <m:strikeBLTR m:val="1"/><m:strikeTLBR m:val="1"/>
              <m:strikeH m:val="1"/>
            </m:borderBoxPr>
            <m:e>
              <m:r>
                <w:rPr><w:color w:val="FF0000"/><w:highlight w:val="yellow"/></w:rPr>
                <m:t>z</m:t>
              </m:r>
            </m:e>
          </m:borderBox>
        </m:oMath>
      </m:oMathPara>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let pages_a = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    let pages_b = paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    assert_eq!(pages_a[0].content_hash(), pages_b[0].content_hash());

    let cmds = &pages_a[0].commands;
    let has_yellow_hl = cmds.iter().any(|c| {
            matches!(c, DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(255, 255, 0))
        });
    assert!(
        has_yellow_hl,
        "expected yellow w:highlight FillRect behind math run"
    );

    let has_red_glyph = cmds.iter().any(|c| {
            matches!(c, DisplayCommand::DrawGlyphRun { color, .. } if *color == Rgba8::rgb(255, 0, 0))
        });
    assert!(
        has_red_glyph,
        "expected red DrawGlyphRun from m:r/w:rPr/w:color"
    );

    let diagonal_strokes = cmds
        .iter()
        .filter(
            |c| matches!(c, DisplayCommand::StrokePath { path, .. } if path.elements().len() == 2),
        )
        .count();
    assert_eq!(
        diagonal_strokes, 2,
        "expected both BLTR and TLBR diagonal strike StrokePaths"
    );

    let black_rules = cmds
        .iter()
        .filter(|c| {
            matches!(
                c,
                DisplayCommand::FillRect { rect, color }
                    if *color == Rgba8::BLACK && rect.width() > 2.0 && rect.height() < 3.0
            )
        })
        .count();
    assert_eq!(
        black_rules, 1,
        "expected horizontal strikeH rule without hidden box borders"
    );
}
