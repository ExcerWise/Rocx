#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use rocx_contracts::{NodeId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontKey, FontRegistry, GlyphSynthesis, ShapedTextMeasurer};
use rocx_layout::{
    BlockBox, CompatibilityModeClass, DocumentLayout, GlyphPositionSlot, LayoutOptions, LineBox,
    PageLayout, ParagraphBox, PositionedRun, PositionedRunKind, RgbColor, SectionColumnBox,
    layout_document_full,
};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{
    DisplayCommand, GlyphRunSemantics, PdfBlockRole, PdfSemanticNode,
    paint_document_layout_with_semantics,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_HEADER,
    REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

fn solid_png_bytes(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba(rgba));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode test png");
    out
}

fn build_semantic_test_package(doc_xml: &str, hdr_xml: &str, png_bytes: Vec<u8>) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading1">
                <w:name w:val="heading 1"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="0"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="32"/></w:rPr>
            </w:style>
            <w:style w:type="paragraph" w:styleId="Heading2">
                <w:name w:val="heading 2"/>
                <w:basedOn w:val="Normal"/>
                <w:pPr><w:outlineLvl w:val="1"/></w:pPr>
                <w:rPr><w:b/><w:sz w:val="26"/></w:rPr>
            </w:style>
        </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdPng" Type="{REL_TYPE_IMAGE}" Target="media/img.png"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com/docs" TargetMode="External"/><Relationship Id="rIdBad" Type="{REL_TYPE_HYPERLINK}" Target="javascript:alert(1)" TargetMode="External"/></Relationships>"#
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

    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn flatten_roles(nodes: &[PdfSemanticNode], out: &mut Vec<PdfBlockRole>) {
    for node in nodes {
        out.push(node.role);
        flatten_roles(&node.children, out);
    }
}

fn collect_figures(nodes: &[PdfSemanticNode], out: &mut Vec<Option<Arc<str>>>) {
    for node in nodes {
        if node.role == PdfBlockRole::Figure {
            out.push(node.alt_text.clone());
        }
        collect_figures(&node.children, out);
    }
}

#[test]
fn semantic_sidecar_preserves_display_list_hashes_and_captures_structure() {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
          <w:body>
            <w:p>
              <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
              <w:bookmarkStart w:id="0" w:name="sec1"/>
              <w:r><w:t>Main Title</w:t></w:r>
              <w:bookmarkEnd w:id="0"/>
            </w:p>
            <w:p>
              <w:r><w:t>Body text with emoji </w:t></w:r>
              <w:r><w:t>A&#x1F600;B</w:t></w:r>
              <w:hyperlink r:id="rIdLink"><w:r><w:t>External</w:t></w:r></w:hyperlink>
              <w:hyperlink w:anchor="sec1"><w:r><w:t>BackTop</w:t></w:r></w:hyperlink>
              <w:hyperlink r:id="rIdBad"><w:r><w:t>Unsafe</w:t></w:r></w:hyperlink>
            </w:p>
            <w:tbl>
              <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
              <w:tr>
                <w:trPr><w:tblHeader/></w:trPr>
                <w:tc><w:p><w:r><w:t>ColA</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>ColB</w:t></w:r></w:p></w:tc>
              </w:tr>
              <w:tr>
                <w:tc><w:p><w:r><w:t>Val1</w:t></w:r></w:p></w:tc>
                <w:tc><w:p><w:r><w:t>Val2</w:t></w:r></w:p></w:tc>
              </w:tr>
            </w:tbl>
            <w:p>
              <w:r>
                <w:drawing>
                  <wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="914400" cy="457200"/>
                    <wp:docPr id="1" name="Diagram" descr="Architecture Diagram"/>
                    <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                  </wp:inline>
                </w:drawing>
              </w:r>
            </w:p>
            <w:sectPr>
              <w:headerReference w:type="default" r:id="rIdHdr"/>
              <w:pgSz w:w="12240" w:h="15840"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let hdr_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Running Header</w:t></w:r></w:p></w:hdr>"#
    );
    let png = solid_png_bytes(16, 16, [255, 0, 0, 255]);
    let pkg = build_semantic_test_package(&doc_xml, &hdr_xml, png);
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let paint_opts = PaintOptions::default();
    let base_lists = paint_document_layout(&layout, &pkg, &fonts, &paint_opts).expect("base paint");
    let (sem_lists, semantics) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &paint_opts)
            .expect("semantic paint");

    assert_eq!(base_lists.len(), sem_lists.len());
    assert_eq!(semantics.len(), sem_lists.len());
    for (a, b) in base_lists.iter().zip(sem_lists.iter()) {
        assert_eq!(a.content_hash(), b.content_hash());
        assert_eq!(a.commands, b.commands);
    }

    let page_sem = &semantics[0];
    assert!(
        !page_sem.run_texts.is_empty(),
        "expected glyph run semantics to be populated"
    );
    let all_run_text: String = page_sem
        .run_texts
        .values()
        .map(|r| r.text.as_ref())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        all_run_text.contains("Main Title"),
        "missing heading run text in: {all_run_text}"
    );
    assert!(
        all_run_text.contains("ColA") && all_run_text.contains("Val1"),
        "missing table cell text in: {all_run_text}"
    );

    fn assert_valid_run_texts(
        list: &rocx_paint_ir::PageDisplayList,
        page_sem: &rocx_paint_ir::PagePdfSemantics,
    ) {
        for (cmd_idx, run_sem) in &page_sem.run_texts {
            assert_eq!(run_sem.command_index, *cmd_idx);
            let cmd = &list.commands[*cmd_idx];
            let glyph_count = match cmd {
                DisplayCommand::DrawGlyphRun { glyphs, .. }
                | DisplayCommand::DrawGlyphRunStyled { glyphs, .. } => glyphs.len(),
                other => panic!("run_texts[{cmd_idx}] points to non-glyph command: {other:?}"),
            };
            assert_eq!(run_sem.glyph_byte_ranges.len(), glyph_count);
            for range in run_sem.glyph_byte_ranges.iter() {
                assert!(range.start <= range.end);
                assert!(range.end <= run_sem.text.len());
                assert!(run_sem.text.is_char_boundary(range.start));
                assert!(run_sem.text.is_char_boundary(range.end));
            }
        }
    }

    fn assert_roles_and_links(page_sem: &rocx_paint_ir::PagePdfSemantics) {
        let mut roles = Vec::new();
        flatten_roles(&page_sem.blocks, &mut roles);
        assert!(roles.contains(&PdfBlockRole::Artifact));
        assert!(roles.contains(&PdfBlockRole::Heading(1)));
        assert!(roles.contains(&PdfBlockRole::Paragraph));
        assert!(roles.contains(&PdfBlockRole::Table));
        assert!(roles.contains(&PdfBlockRole::TableRow));
        assert!(roles.contains(&PdfBlockRole::TableCell { is_header: true }));
        assert!(roles.contains(&PdfBlockRole::TableCell { is_header: false }));

        let mut figures = Vec::new();
        collect_figures(&page_sem.blocks, &mut figures);
        assert!(
            figures
                .iter()
                .any(|alt| alt.as_deref() == Some("Architecture Diagram")),
            "expected Figure with descr alt-text, got: {figures:?}"
        );

        assert!(
        page_sem
            .links
            .iter()
            .any(|l| !l.is_internal_bookmark && l.target.as_ref() == "https://example.com/docs"),
        "expected external https link, got: {:?}",
        page_sem.links
    );
        assert!(
            page_sem
                .links
                .iter()
                .any(|l| l.is_internal_bookmark && l.target.as_ref() == "#sec1"),
            "expected internal #sec1 bookmark link, got: {:?}",
            page_sem.links
        );
        assert!(
            !page_sem
                .links
                .iter()
                .any(|l| l.target.contains("javascript:")),
            "unsafe link must not be present: {:?}",
            page_sem.links
        );
    }

    assert_valid_run_texts(&sem_lists[0], page_sem);
    assert_roles_and_links(page_sem);
}

#[test]
fn utf16_cluster_slicing_handles_ligatures_surrogates_rtl_and_synthetic_fallbacks() {
    // Paragraph text: "fi😀سلام"
    // UTF-16 indices:
    //   "fi" -> 0..2 (UTF-8 0..2)
    //   "😀" -> 2..4 (UTF-8 2..6)
    //   "س" -> 4..5 (UTF-8 6..8)
    //   "ل" -> 5..6 (UTF-8 8..10)
    //   "ا" -> 6..7 (UTF-8 10..12)
    //   "م" -> 7..8 (UTF-8 12..14)
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p><w:r><w:t>fi&#x1F600;&#x0633;&#x0644;&#x0627;&#x0645;</w:t></w:r></w:p>
          </w:body>
        </w:document>"#
    );
    let pkg = build_semantic_test_package(
        &doc_xml,
        &format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#),
        solid_png_bytes(4, 4, [0, 0, 0, 255]),
    );
    let main_id = pkg.main_part_id().clone();
    let para_elem = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(|n| n.as_element())
        .find(|e| e.local_name.as_ref() == "body")
        .and_then(|b| b.children.iter().find_map(|n| n.as_element()))
        .expect("paragraph node");
    let para_id: NodeId = para_elem.id;

    let make_run =
        |kind: PositionedRunKind, is_rtl: bool, glyphs: Vec<GlyphPositionSlot>| PositionedRun {
            part_id: main_id.clone(),
            paragraph_id: para_id,
            utf16_start: 0,
            utf16_len: 8,
            is_rtl,
            x_pt: 72.0,
            baseline_y_pt: 72.0,
            width_pt: 40.0,
            ascent_pt: 10.0,
            descent_pt: 2.0,
            font_key: FontKey(1),
            font_size_pt: 12.0,
            synthesis: GlyphSynthesis::default(),
            color: RgbColor::new(0, 0, 0),
            underline: rocx_layout::UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: rocx_layout::VerticalAlign::Baseline,
            kind,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(glyphs),
            extras: None,
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: rocx_layout::LegacyTextEffects::default(),
        };

    // Run 0: ligature "fi" (2 UTF-16 units) + surrogate emoji "😀" (2 UTF-16 units)
    let ltr_run = make_run(
        PositionedRunKind::Text,
        false,
        vec![
            GlyphPositionSlot {
                glyph_id: 101,
                cluster_utf16: 0,
                x_pt: 72.0,
                y_pt: 72.0,
                advance_pt: 8.0,
                utf16_len: 2,
            },
            GlyphPositionSlot {
                glyph_id: 102,
                cluster_utf16: 2,
                x_pt: 80.0,
                y_pt: 72.0,
                advance_pt: 12.0,
                utf16_len: 2,
            },
        ],
    );
    // Run 1: RTL glyphs in visual order ("م", "ا", "ل", "س")
    let rtl_run = make_run(
        PositionedRunKind::Text,
        true,
        vec![
            GlyphPositionSlot {
                glyph_id: 204,
                cluster_utf16: 7,
                x_pt: 92.0,
                y_pt: 72.0,
                advance_pt: 5.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 203,
                cluster_utf16: 6,
                x_pt: 97.0,
                y_pt: 72.0,
                advance_pt: 5.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 202,
                cluster_utf16: 5,
                x_pt: 102.0,
                y_pt: 72.0,
                advance_pt: 5.0,
                utf16_len: 1,
            },
            GlyphPositionSlot {
                glyph_id: 201,
                cluster_utf16: 4,
                x_pt: 107.0,
                y_pt: 72.0,
                advance_pt: 5.0,
                utf16_len: 1,
            },
        ],
    );
    // Run 2: Synthetic ListMarker with arbitrary/out-of-bounds cluster should fall back safely to empty
    let marker_run = make_run(
        PositionedRunKind::ListMarker,
        false,
        vec![GlyphPositionSlot {
            glyph_id: 300,
            cluster_utf16: 9999,
            x_pt: 54.0,
            y_pt: 72.0,
            advance_pt: 6.0,
            utf16_len: 1,
        }],
    );

    let line = LineBox {
        line_index: 0,
        rect: kurbo::Rect::new(54.0, 60.0, 120.0, 76.0),
        baseline_y_pt: 72.0,
        ascent_pt: 10.0,
        descent_pt: 2.0,
        is_rtl: false,
        is_last_line_of_paragraph: true,
        ended_by_manual_break: false,
        ended_by_page_break: false,
        ended_with_hyphen: false,
        utf16_start: 0,
        utf16_end: 8,
        runs: Arc::from(vec![marker_run, ltr_run, rtl_run]),
        spacers: Arc::from([]),
        list_bullet_image: None,
        tab_leaders: Arc::from([]),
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
        part_id: main_id,
        paragraph_id: para_id,
        style_id: None,
        rect: kurbo::Rect::new(54.0, 60.0, 120.0, 76.0),
        content_rect: kurbo::Rect::new(54.0, 60.0, 120.0, 76.0),
        utf16_len: 8,
        is_rtl: false,
        empty_line_height_pt: 14.0,
        empty_baseline_y_pt: 72.0,
        empty_caret_x_pt: 54.0,
        lines: Arc::from(vec![line]),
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
    let layout = DocumentLayout {
        pages: Arc::from(vec![Arc::new(PageLayout {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: Arc::from("1"),
            section_index: 0,
            section_page_index: 0,
            section_page_count: 1,
            width_pt: 612.0,
            height_pt: 792.0,
            content_rect: kurbo::Rect::new(54.0, 54.0, 558.0, 738.0),
            is_blank_filler: false,
            headers: Arc::from([]),
            footers: Arc::from([]),
            columns: Arc::from(vec![SectionColumnBox {
                column_index: 0,
                rect: kurbo::Rect::new(54.0, 54.0, 558.0, 738.0),
                blocks: Arc::from(vec![BlockBox::Paragraph(Arc::new(para))]),
            }]),
            column_separators: Arc::from([]),
            footnotes: Arc::from([]),
            endnotes: Arc::from([]),
            note_separators: Arc::from([]),
            note_separator_blocks: Arc::from([]),
            floating_anchors: Arc::from([]),
            page_borders: Arc::from([]),
            page_borders_in_front: true,
            paper_tray_id: None,
            forms_protected: false,
            watermarks: Arc::from([]),
            comment_highlights: Vec::new(),
            comment_anchors: Vec::new(),
            comment_balloons: Vec::new(),
            author_colors: BTreeMap::new(),
            line_numbers: Arc::from([]),
            text_direction: rocx_fonts::TextDirection::LrTb,
        })]),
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
        view_mode: rocx_contracts::DocumentViewMode::PrintLayout,
        viewport_width_pt: None,
        paragraph_composer: rocx_contracts::ParagraphComposerMode::Greedy,
        page_background: None,
        query_index: Default::default(),
        mail_merge_skipped: false,
    };

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let (_, semantics) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint with semantics");

    let run_sems: Vec<&GlyphRunSemantics> = semantics[0].run_texts.values().collect();
    assert_eq!(run_sems.len(), 3, "expected semantics entry for all 3 runs");
    assert_eq!(run_sems[0].text.as_ref(), "");
    assert_eq!(run_sems[0].glyph_byte_ranges.len(), 1);
    assert_eq!(run_sems[0].glyph_byte_ranges[0], 0..0);

    assert_eq!(run_sems[1].text.as_ref(), "fi😀");
    assert_eq!(run_sems[1].glyph_byte_ranges.as_ref(), &[0..2, 2..6]);

    assert_eq!(run_sems[2].text.as_ref(), "سلام");
    assert_eq!(
        run_sems[2].glyph_byte_ranges.as_ref(),
        &[6..8, 4..6, 2..4, 0..2]
    );
}

#[test]
fn decorative_drawing_emits_pdf_artifact_instead_of_figure() {
    let adec_ns = "http://schemas.microsoft.com/office/drawing/2017/decorative";
    let dec_ext_uri = "{C183D7F6-B498-43B3-948B-1728B52AA6E4}";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
          <w:body>
            <w:p>
              <w:r>
                <w:drawing>
                  <wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="914400" cy="457200"/>
                    <wp:docPr id="1" name="Chart" descr="Revenue Chart"/>
                    <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                  </wp:inline>
                </w:drawing>
              </w:r>
            </w:p>
            <w:p>
              <w:r>
                <w:drawing>
                  <wp:inline distT="0" distB="0" distL="0" distR="0">
                    <wp:extent cx="457200" cy="457200"/>
                    <wp:docPr id="2" name="Spacer" descr="Ignored Decorative Alt">
                      <a:extLst>
                        <a:ext uri="{dec_ext_uri}">
                          <adec:decorative xmlns:adec="{adec_ns}" val="1"/>
                        </a:ext>
                      </a:extLst>
                    </wp:docPr>
                    <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:blipFill><a:blip r:embed="rIdPng"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                  </wp:inline>
                </w:drawing>
              </w:r>
            </w:p>
            <w:sectPr>
              <w:pgSz w:w="12240" w:h="15840"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let hdr_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"/>"#);
    let png = solid_png_bytes(16, 16, [0, 128, 255, 255]);
    let pkg = build_semantic_test_package(&doc_xml, &hdr_xml, png);
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

    let (lists, semantics) =
        paint_document_layout_with_semantics(&layout, &pkg, &fonts, &PaintOptions::default())
            .expect("paint with semantics");

    let page_sem = &semantics[0];
    let mut figures = Vec::new();
    collect_figures(&page_sem.blocks, &mut figures);
    assert_eq!(
        figures.len(),
        1,
        "only non-decorative drawing should emit PdfBlockRole::Figure, got: {figures:?}"
    );
    assert_eq!(figures[0].as_deref(), Some("Revenue Chart"));

    let mut roles = Vec::new();
    flatten_roles(&page_sem.blocks, &mut roles);
    assert!(
        roles.contains(&PdfBlockRole::Artifact),
        "decorative drawing must emit PdfBlockRole::Artifact, got roles: {roles:?}"
    );

    let draw_img_cmds: Vec<usize> = lists[0]
        .commands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(c, DisplayCommand::DrawImage { .. }).then_some(i))
        .collect();
    assert_eq!(draw_img_cmds.len(), 2);

    fn has_artifact_covering(nodes: &[PdfSemanticNode], cmd_idx: usize) -> bool {
        nodes.iter().any(|n| {
            (n.role == PdfBlockRole::Artifact && (n.start_cmd..n.end_cmd).contains(&cmd_idx))
                || has_artifact_covering(&n.children, cmd_idx)
        })
    }
    assert!(
        has_artifact_covering(&page_sem.blocks, draw_img_cmds[1]),
        "second drawing command {} must be covered by PdfBlockRole::Artifact",
        draw_img_cmds[1]
    );
}
