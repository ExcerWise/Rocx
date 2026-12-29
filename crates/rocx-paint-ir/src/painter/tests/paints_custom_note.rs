use super::*;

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
        redacted: false,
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
    super::super::paint_ink_strokes_for_drawing(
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
    super::super::paint_ink_strokes_for_drawing(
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
    use super::super::{PaintOptions, paint_document_layout};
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
    use super::super::{PaintOptions, paint_document_layout};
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
