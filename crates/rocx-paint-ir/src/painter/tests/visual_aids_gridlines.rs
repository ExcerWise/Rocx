use super::*;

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
    let dark_adapted = super::super::adapt_color_for_dark_canvas(Rgba8::BLACK, true);
    let glyphs = vec![PositionedGlyph {
        glyph_id: 1,
        x: 72.0,
        y: 100.0,
    }];
    super::super::push_glyph_run(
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
    let mut ctx = super::super::PaintCtx {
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
        language_tag: super::super::LanguageTagPaintState::default(),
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
    super::super::paint_run(&mut ctx, &run, 0, &mut page);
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
    let adapted = super::super::adapt_color_for_dark_canvas(muted, true);
    assert!(dark_pages[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::DrawGlyphRun { color, .. } if *color == adapted
    )));
}
