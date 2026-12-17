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
        super::super::format_subdocument_card_label(&unlocked_box),
        "Subdocument: chapters/ch1.docx [rId5]"
    );
    let locked_box = SubDocumentBox {
        locked: true,
        ..unlocked_box
    };
    assert_eq!(
        super::super::format_subdocument_card_label(&locked_box),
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
    let mut ctx = super::super::PaintCtx {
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
        language_tag: super::super::LanguageTagPaintState::default(),
        line_number_color: crate::Rgba8::BLACK,
        active_text_warp: None,
    };
    let mut list1 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list1)
        .unwrap();
    assert_eq!(ctx.filtered_raster_cache.len(), 1);

    let mut list2 = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    super::super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list2)
        .unwrap();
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
    super::super::paint_embedded_drawing_media(&mut ctx, &drawing_box, &rel_id, &mut list3)
        .unwrap();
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

    use super::super::PaintOptions;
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
    let mut ctx = super::super::PaintCtx {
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
        language_tag: super::super::LanguageTagPaintState::default(),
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
    super::super::paint_drawing_box(&mut ctx, &base, 0, &mut list_solid).unwrap();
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
        super::super::paint_drawing_box(&mut ctx, &db, 0, &mut list).unwrap();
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

    use super::super::{PaintOptions, paint_diagram_shapes_preview, paint_document_layout};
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

    use super::super::{paint_diagram_shapes_preview, relative_luma};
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

    use super::super::{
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
