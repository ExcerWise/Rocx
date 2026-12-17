#![forbid(unsafe_code)]

//! Task 11 Layer-2 end-to-end M2 determinism corpus & paint-layer adversarial security suite.
//! Exercises every M2 typography, section, header/footer, watermark, column, table, field,
//! note, drawing, SVG, OMML, and proofing capability under `DiscoveryMode::BundledOnly`,
//! verifies `include_proofing_squiggles: false` omits all squiggles, pins exact golden
//! `PageDisplayList::content_hash()` constants, and tests adversarial paint security boundaries.

#[path = "common/m2_corpus.rs"]
mod m2_corpus;

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{
    DiscoveryMode, FontFallbackSpec, FontRegistry, ShapedTextMeasurer, ShapingOptions,
    segment_paragraph_runs, shape_run,
};
use rocx_layout::{
    BlockBox, BorderEdgeKind, DocumentLayout, HeaderFooterRole, InlineSpacerKind, LayoutOptions,
    MAX_IMAGE_DIMENSION_PX, PageLayout, ParagraphBox, PositionedRun, PositionedRunKind, RgbColor,
    SectionColumnBox, layout_document_full,
};
use rocx_paint_ir::images::{decode_raster_image, translate_svg_to_commands};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, PageDisplayList, PaintError, Rgba8, StrokeDash};
use rocx_proof::ProofEngine;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

fn run_corpus_pipeline(
    docx_bytes: &[u8],
    include_squiggles: bool,
) -> (FontRegistry, DocumentLayout, Vec<PageDisplayList>) {
    let pkg = OoxmlPackage::from_bytes(docx_bytes, &ResourceLimits::DEFAULT)
        .expect("open corpus docx")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout corpus");
    let painted = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            include_proofing_squiggles: include_squiggles,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint corpus");
    (fonts, layout, painted)
}

fn collect_page_paragraphs(page: &PageLayout) -> Vec<&ParagraphBox> {
    let mut out = Vec::new();
    for col in page.columns.iter() {
        for blk in col.blocks.iter() {
            if let BlockBox::Paragraph(p) = blk {
                out.push(p.as_ref());
            }
        }
    }
    out
}

fn shape_expected_glyph_ids(
    fonts: &FontRegistry,
    family: &str,
    text: &str,
    is_rtl: bool,
) -> Vec<u32> {
    let spec = FontFallbackSpec {
        ascii: Some(family),
        h_ansi: Some(family),
        east_asia: Some(family),
        cs: Some(family),
        hint: None,
    };
    let segs = segment_paragraph_runs(text, is_rtl, &spec);
    let script = segs.first().expect("non-empty segmented script").script;
    let shaped = shape_run(
        fonts,
        text,
        &spec,
        is_rtl,
        script,
        &ShapingOptions::default(),
    )
    .expect("shape expected text");
    shaped.glyphs.iter().map(|g| g.glyph_id).collect()
}

fn column_content_height(col: &SectionColumnBox) -> f64 {
    let Some(first) = col.blocks.first() else {
        return 0.0;
    };
    let Some(last) = col.blocks.last() else {
        return 0.0;
    };
    last.rect().y1 - first.rect().y0
}

fn assert_sections_columns_and_notes(layout: &DocumentLayout, expected_intro_glyphs: &[u32]) {
    // Portrait and landscape page sizes.
    assert!(
        layout
            .pages
            .iter()
            .any(|p| (p.width_pt - 612.0).abs() < 0.5 && (p.height_pt - 792.0).abs() < 0.5)
    );
    assert!(
        layout
            .pages
            .iter()
            .any(|p| (p.width_pt - 792.0).abs() < 0.5 && (p.height_pt - 612.0).abs() < 0.5)
    );

    // Continuous 2-column balancing followed by single-column continuous section on the same page.
    let col_page = layout
        .pages
        .iter()
        .find(|p| p.columns.iter().filter(|c| c.rect.width() < 250.0).count() == 2)
        .expect("page with 2-column continuous band");
    let narrow_cols: Vec<&SectionColumnBox> = col_page
        .columns
        .iter()
        .filter(|c| c.rect.width() < 250.0)
        .collect();
    assert_eq!(narrow_cols.len(), 2);
    assert!(
        narrow_cols[0].blocks.len() >= 3 && narrow_cols[1].blocks.len() >= 3,
        "continuous 2-col band must balance blocks across both columns: left={}, right={}",
        narrow_cols[0].blocks.len(),
        narrow_cols[1].blocks.len()
    );
    let left_h = column_content_height(narrow_cols[0]);
    let right_h = column_content_height(narrow_cols[1]);
    assert!(
        (left_h - right_h).abs() <= 30.0,
        "balanced 2-col heights must be close: left_h={left_h:.2}, right_h={right_h:.2}"
    );
    assert!(
        col_page
            .column_separators
            .iter()
            .any(|s| s.edge == BorderEdgeKind::ColumnSeparator)
    );
    assert!(
        col_page
            .columns
            .iter()
            .any(|c| c.rect.width() > 400.0 && !c.blocks.is_empty()),
        "trailing single-column continuous band must share page with balanced columns"
    );

    // titlePg + evenAndOddHeaders + STYLEREF Heading1 + rotated watermark.
    let first_hdr = layout.pages[0]
        .headers
        .iter()
        .find(|h| h.role == HeaderFooterRole::HeaderFirst)
        .expect("page 0 HeaderFirst");
    let BlockBox::Paragraph(hdr_p) = &first_hdr.blocks[0] else {
        panic!("expected paragraph in HeaderFirst");
    };
    let styleref_run = hdr_p.lines[0]
        .runs
        .iter()
        .find(|r| r.kind == PositionedRunKind::FieldResult)
        .expect("STYLEREF Heading1 FieldResult in HeaderFirst");
    let hdr_glyphs: Vec<u32> = styleref_run.glyphs.iter().map(|g| g.glyph_id).collect();
    assert_eq!(
        hdr_glyphs, expected_intro_glyphs,
        "STYLEREF Heading1 must resolve to 'M2 Typography Corpus'"
    );
    assert!(layout.pages.iter().any(|p| {
        p.headers
            .iter()
            .any(|h| h.role == HeaderFooterRole::HeaderEven)
    }));
    assert!(layout.pages.iter().any(|p| {
        p.headers
            .iter()
            .any(|h| h.role == HeaderFooterRole::HeaderDefault)
            && !p.watermarks.is_empty()
    }));

    // Footnote overflow continuationSeparator + docEnd endnotes.
    assert!(layout.pages.iter().any(|p| {
        p.note_separators.iter().any(|s| {
            s.edge == BorderEdgeKind::NoteSeparator
                && (s.rect.width() - p.content_rect.width()).abs() < 1.5
        })
    }));
    assert!(layout.pages.iter().any(|p| !p.endnotes.is_empty()));
}

fn assert_typography_fields_and_rtl(layout: &DocumentLayout, fonts: &FontRegistry) {
    assert_eq!(layout.toc_entries.len(), 2);
    let sec_intro = layout.bookmarks.get("sec_intro").expect("sec_intro");
    let sec_landscape = layout
        .bookmarks
        .get("sec_landscape")
        .expect("sec_landscape");
    assert_eq!(sec_intro.display_page_number, "1");
    assert_ne!(sec_landscape.display_page_number, "0");
    assert_eq!(layout.toc_entries[0].title, "M2 Typography Corpus");
    assert_eq!(
        layout.toc_entries[0].page_number,
        sec_intro.display_page_number
    );
    assert_eq!(layout.toc_entries[1].title, "Landscape Table Section");
    assert_eq!(
        layout.toc_entries[1].page_number,
        sec_landscape.display_page_number
    );

    let p0_paras = collect_page_paragraphs(&layout.pages[0]);

    // Synthesized TOC rows on page 0 contain FieldResult titles/pages and dot tab leaders.
    let toc_field_runs: Vec<&PositionedRun> = p0_paras
        .iter()
        .take(2)
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.kind == PositionedRunKind::FieldResult)
        .collect();
    assert!(toc_field_runs.len() >= 4);
    assert!(
        p0_paras
            .iter()
            .take(2)
            .any(|p| p.lines.iter().any(|l| !l.tab_leaders.is_empty())),
        "TOC lines must emit dot TabLeaderBox"
    );

    // PAGEREF sec_landscape and NUMPAGES resolve to settled non-"0" glyph sequences.
    let expected_pageref_glyphs =
        shape_expected_glyph_ids(fonts, "Calibri", &sec_landscape.display_page_number, false);
    let expected_numpages_glyphs =
        shape_expected_glyph_ids(fonts, "Calibri", &layout.pages.len().to_string(), false);
    let pageref_runs: Vec<Vec<u32>> = p0_paras
        .iter()
        .skip(2)
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.kind == PositionedRunKind::FieldResult)
        .map(|r| r.glyphs.iter().map(|g| g.glyph_id).collect())
        .collect();
    assert!(
        pageref_runs.contains(&expected_pageref_glyphs),
        "PAGEREF sec_landscape must resolve to page {}",
        sec_landscape.display_page_number
    );
    assert!(
        pageref_runs.contains(&expected_numpages_glyphs),
        "NUMPAGES must resolve to {}",
        layout.pages.len()
    );

    // Symbol + Wingdings list markers and inline <w:sym> emit expected non-.notdef glyphs.
    let list_marker_glyphs: Vec<Vec<u32>> = p0_paras
        .iter()
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.kind == PositionedRunKind::ListMarker)
        .map(|r| r.glyphs.iter().map(|g| g.glyph_id).collect())
        .collect();
    let expected_sym_bullet = shape_expected_glyph_ids(fonts, "Symbol", "\u{F0B7}", false);
    let expected_wd_bullet = shape_expected_glyph_ids(fonts, "Wingdings", "\u{F0A7}", false);
    assert_ne!(expected_sym_bullet, vec![0]);
    assert_ne!(expected_wd_bullet, vec![0]);
    assert!(list_marker_glyphs.contains(&expected_sym_bullet));
    assert!(list_marker_glyphs.contains(&expected_wd_bullet));

    let expected_sym_inline = shape_expected_glyph_ids(fonts, "Symbol", "\u{F061}", false);
    let expected_wd_inline = shape_expected_glyph_ids(fonts, "Wingdings", "\u{F06C}", false);
    assert_ne!(expected_sym_inline, vec![0]);
    assert_ne!(expected_wd_inline, vec![0]);
    let font_sample_glyph_runs: Vec<Vec<u32>> = p0_paras
        .iter()
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .map(|r| r.glyphs.iter().map(|g| g.glyph_id).collect())
        .collect();
    assert!(font_sample_glyph_runs.contains(&expected_sym_inline));
    assert!(font_sample_glyph_runs.contains(&expected_wd_inline));

    // RTL Arabic / LTR mixed line emits both RTL and LTR runs with non-empty glyphs.
    let rtl_para = p0_paras
        .iter()
        .copied()
        .find(|p| p.is_rtl)
        .expect("mixed RTL Arabic / LTR paragraph");
    assert!(
        rtl_para
            .lines
            .iter()
            .any(|l| l.runs.iter().any(|r| r.is_rtl && !r.glyphs.is_empty())
                && l.runs.iter().any(|r| !r.is_rtl && !r.glyphs.is_empty())),
        "mixed bidi paragraph must emit both RTL and LTR positioned runs"
    );
}

fn assert_wrap_tight_and_omml(layout: &DocumentLayout) {
    // wp:wrapTight polygon populates floating_anchors and narrows lines overlapping the diamond.
    let anchor_page = layout
        .pages
        .iter()
        .find(|p| !p.floating_anchors.is_empty())
        .expect("page with wp:wrapTight anchor");
    let anchor = &anchor_page.floating_anchors[0];
    assert!(anchor.wrap_polygon_pt.len() >= 4);
    let col0_rect = anchor_page.columns[0].rect;
    let wrapped_narrow_lines = anchor_page.columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p),
            BlockBox::Table(_) | BlockBox::SubDocument(_) => None,
        })
        .filter(|p| p.rect.y0 < anchor.rect.y1 && p.rect.y1 > anchor.rect.y0)
        .flat_map(|p| p.lines.iter())
        .filter(|l| l.rect.x0 > col0_rect.x0 + 20.0 && l.rect.width() < col0_rect.width() - 20.0)
        .count();
    assert!(
        wrapped_narrow_lines >= 1,
        "wp:wrapTight anchor must narrow and shift overlapping lines beside the diamond"
    );

    // OMML quadratic formula emits Equation spacer with runs, fraction/radical rules, and radical path.
    let mut math_boxes = Vec::new();
    for page in layout.pages.iter() {
        for p in collect_page_paragraphs(page) {
            for line in p.lines.iter() {
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::Equation(Some(mb)) = &sp.kind {
                        math_boxes.push(Arc::clone(mb));
                    }
                }
            }
        }
    }
    assert!(!math_boxes.is_empty(), "expected OMML MathLayoutBox");
    assert!(
        math_boxes
            .iter()
            .any(|mb| !mb.runs.is_empty() && !mb.rules.is_empty() && !mb.paths.is_empty()),
        "OMML quadratic box must include runs, fraction/radical rules, and radical path"
    );
}

fn assert_table_structure_and_borders(layout: &DocumentLayout) {
    // Splitting landscape table: repeating tblHeader, gridSpan=2, vMerge row_span=2, tcBorders precedence.
    let mut all_tables = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Table(tbl) = blk {
                    all_tables.push(Arc::clone(tbl));
                }
            }
        }
    }
    assert!(all_tables.len() >= 2, "table must split across pages");
    assert!(
        all_tables
            .iter()
            .any(|t| t.rows.iter().any(|r| r.is_repeated_header)),
        "split table must repeat tblHeader row"
    );
    assert!(
        all_tables.iter().any(|t| t
            .rows
            .iter()
            .flat_map(|r| r.cells.iter())
            .any(|c| c.grid_span == 2)),
        "table must resolve gridSpan=2 header cell"
    );
    assert!(
        all_tables.iter().any(|t| t
            .rows
            .iter()
            .flat_map(|r| r.cells.iter())
            .any(|c| c.row_span == 2)),
        "table must resolve vMerge restart/continue cell with row_span=2"
    );
    let red_layout = RgbColor::new(0xFF, 0x00, 0x00);
    let blue_layout = RgbColor::new(0x00, 0x00, 0xFF);
    assert!(
        all_tables
            .iter()
            .any(|t| t.borders.iter().any(|b| b.color == red_layout))
    );
    assert!(all_tables.iter().any(|t| {
        t.borders
            .iter()
            .any(|b| b.color == blue_layout && b.style_val.as_ref() == "double")
    }));
}

fn assert_painted_primitives(painted_with: &[PageDisplayList]) {
    let all_cmds: Vec<&DisplayCommand> = painted_with.iter().flat_map(|p| &p.commands).collect();
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::DrawImage { .. }))
    );
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillRect { .. }))
    );
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePath { .. }))
    );
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::FillPath { .. }))
    );
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushTransform(_)))
    );
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::PushOpacity(_)))
    );
    assert!(all_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePath { color, .. }
            if *color == Rgba8::rgb(0xFF, 0x00, 0x00)
    )));
    assert!(all_cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::StrokePathStyled { color, dash: StrokeDash::Double, .. }
            if *color == Rgba8::rgb(0x00, 0x00, 0xFF)
    )));
    assert!(
        all_cmds
            .iter()
            .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
        "misspelled words must emit SpellSquiggle when include_proofing_squiggles=true"
    );
}

fn assert_drawings_omml_and_tables(layout: &DocumentLayout, painted_with: &[PageDisplayList]) {
    assert_wrap_tight_and_omml(layout);
    assert_table_structure_and_borders(layout);
    assert_painted_primitives(painted_with);
}

fn assert_corpus_capabilities(
    fonts: &FontRegistry,
    layout: &DocumentLayout,
    painted_with: &[PageDisplayList],
) {
    let expected_intro_glyphs =
        shape_expected_glyph_ids(fonts, "Calibri", "M2 Typography Corpus", false);
    assert_sections_columns_and_notes(layout, &expected_intro_glyphs);
    assert_typography_fields_and_rtl(layout, fonts);
    assert_drawings_omml_and_tables(layout, painted_with);
}

const EXPECTED_DISPLAY_LIST_HASHES_WITH_SQUIGGLES: [u64; 5] = [
    0x4da8_5bcb_5ec1_272d,
    0x2a9a_a71b_4146_3b10,
    0xd4b1_f623_1267_5b01,
    0xed29_9555_25ea_4e87,
    0xba02_b709_cfc2_e01a,
];

const EXPECTED_DISPLAY_LIST_HASHES_NO_SQUIGGLES: [u64; 5] = [
    0x8fbc_575f_078c_0bd3,
    0x2e35_e1fd_91be_8400,
    0x2b98_d973_b920_2d57,
    0x690e_605e_ec63_8658,
    0xd78c_edee_2ce1_ce2f,
];

#[test]
fn m2_corpus_display_list_hashes_are_deterministic_and_omit_squiggles_when_disabled() {
    let docx_bytes = m2_corpus::build_m2_corpus_docx_bytes();

    let (fonts, layout_a, with_sq_a) = run_corpus_pipeline(&docx_bytes, true);
    let (_fonts_b, _layout_b, with_sq_b) = run_corpus_pipeline(&docx_bytes, true);
    let (_fonts_c, _layout_c, without_sq) = run_corpus_pipeline(&docx_bytes, false);

    assert_corpus_capabilities(&fonts, &layout_a, &with_sq_a);

    assert_eq!(with_sq_a.len(), 5);
    assert_eq!(with_sq_a.len(), with_sq_b.len());
    assert_eq!(with_sq_a.len(), without_sq.len());

    // Print mode (`include_proofing_squiggles: false`) omits every SpellSquiggle cleanly.
    for page in &without_sq {
        assert!(
            !page
                .commands
                .iter()
                .any(|c| matches!(c, DisplayCommand::SpellSquiggle { .. })),
            "page {} leaked SpellSquiggle when include_proofing_squiggles=false",
            page.page_index
        );
    }

    let hashes_with_a: Vec<u64> = with_sq_a
        .iter()
        .map(PageDisplayList::content_hash)
        .collect();
    let hashes_with_b: Vec<u64> = with_sq_b
        .iter()
        .map(PageDisplayList::content_hash)
        .collect();
    let hashes_without: Vec<u64> = without_sq
        .iter()
        .map(PageDisplayList::content_hash)
        .collect();
    assert_eq!(hashes_with_a, hashes_with_b);
    assert_ne!(hashes_with_a, hashes_without);
    assert_eq!(hashes_with_a, EXPECTED_DISPLAY_LIST_HASHES_WITH_SQUIGGLES);
    assert_eq!(hashes_without, EXPECTED_DISPLAY_LIST_HASHES_NO_SQUIGGLES);
}

#[test]
fn paint_security_rejects_hostile_svg_oversized_png_and_external_relationships() {
    let rect = kurbo::Rect::new(0.0, 0.0, 80.0, 40.0);

    // 1. External <image xlink:href="https://..."> and <image href="file:///..."> emit zero DrawImage.
    for hostile_svg in [
        br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40">
            <image xlink:href="https://evil.example/track.png" width="40" height="40"/>
            <rect x="2" y="2" width="12" height="12" fill="#114488"/>
        </svg>"##
            .as_slice(),
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
            <image href="file:///etc/passwd" width="40" height="40"/>
            <rect x="2" y="2" width="12" height="12" fill="#114488"/>
        </svg>"##
            .as_slice(),
    ] {
        let cmds = translate_svg_to_commands(hostile_svg, rect, 0.0, false, false)
            .expect("hostile href svg translates offline without external fetch");
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, DisplayCommand::DrawImage { .. })),
            "external image URI must never emit DrawImage"
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, DisplayCommand::FillPath { .. })),
            "safe sibling vector rect still renders"
        );
    }

    // 2. Billion-laughs DTD entity bomb & mixed CSS url(#c); url(https://...) fail with InvalidSvg.
    let billion_laughs = br#"<?xml version="1.0"?>
        <!DOCTYPE svg [
            <!ENTITY lol "lol">
            <!ENTITY lol1 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
            <!ENTITY lol2 "&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;">
        ]>
        <svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><text>&lol2;</text></svg>"#;
    assert!(matches!(
        translate_svg_to_commands(billion_laughs, rect, 0.0, false, false),
        Err(PaintError::InvalidSvg(_))
    ));

    let mixed_css = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
        <clipPath id="c"><rect width="20" height="20"/></clipPath>
        <rect width="40" height="40" style="clip-path:url(#c); fill:url(https://evil.example/leak.svg)"/>
    </svg>"##;
    assert!(matches!(
        translate_svg_to_commands(mixed_css, rect, 0.0, false, false),
        Err(PaintError::InvalidSvg(_))
    ));

    // 3. Recursive <use> loop fails cleanly with InvalidSvg without stack overflow or looping.
    let recursive_use = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
        <defs>
            <g id="a"><use href="#b"/></g>
            <g id="b"><use href="#a"/></g>
        </defs>
        <use href="#a"/>
    </svg>"##;
    assert!(matches!(
        translate_svg_to_commands(recursive_use, rect, 0.0, false, false),
        Err(PaintError::InvalidSvg(_))
    ));

    // 4. Hostile PNG dimensions & malformed PNG bytes fail decode_raster_image cleanly.
    assert!(matches!(
        decode_raster_image(&[]),
        Err(PaintError::InvalidRasterImage(_))
    ));
    assert!(matches!(
        decode_raster_image(b"\x89PNG\r\n\x1a\ncorrupt"),
        Err(PaintError::InvalidRasterImage(_) | PaintError::UnsupportedImageFormat(_))
    ));
    let mut bomb_ihdr = Vec::from(*b"\x89PNG\r\n\x1a\n");
    bomb_ihdr.extend_from_slice(&13_u32.to_be_bytes());
    bomb_ihdr.extend_from_slice(b"IHDR");
    bomb_ihdr.extend_from_slice(&(MAX_IMAGE_DIMENSION_PX + 1).to_be_bytes());
    bomb_ihdr.extend_from_slice(&16_u32.to_be_bytes());
    bomb_ihdr.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    assert!(matches!(
        decode_raster_image(&bomb_ihdr),
        Err(PaintError::ImageLimitExceeded(_) | PaintError::InvalidRasterImage(_))
    ));

    // 5. External relationship (`TargetMode="External"`) is rejected at paint time.
    let ext_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}">
            <w:body>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="457200" cy="457200"/><wp:docPr id="1" name="Ext"/>
                    <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                        <pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Ext"/><pic:cNvPicPr/></pic:nvPicPr>
                        <pic:blipFill><a:blip r:embed="rIdExt"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                        <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
                    </a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdExt" Type="{REL_TYPE_IMAGE}" Target="https://evil.example/track.png" TargetMode="External"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ext_parts = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), ext_doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
    ];
    let ext_zip = write_zip_deterministic(&ext_parts).expect("ext zip");
    let ext_pkg = OoxmlPackage::from_bytes(&ext_zip, &ResourceLimits::DEFAULT)
        .expect("open ext pkg")
        .0;
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let ext_layout = layout_document_full(&ext_pkg, &measurer, None, &LayoutOptions::default())
        .expect("ext layout");
    let ext_err = paint_document_layout(&ext_layout, &ext_pkg, &fonts, &PaintOptions::default())
        .expect_err("external rel must fail at paint time");
    assert!(matches!(
        ext_err,
        PaintError::ExternalRelationshipRejected { .. }
    ));
}

#[test]
fn m16_bundled_only_determinism_layout_and_paint_hashes_match() {
    use rocx_store::{ROCX_EXT_NS, W14_NS};

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}">
            <w:body>
                <w:p>
                    <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="120" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/><w:sz w:val="24"/></w:rPr><w:t>D</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r>
                        <w:rPr>
                            <w:rFonts w:ascii="Carlito" w:hAnsi="Carlito"/>
                            <w:sz w:val="22"/>
                            <w14:ligatures w14:val="standardContextual"/>
                            <w14:numForm w14:val="oldStyle"/>
                            <w14:numSpacing w14:val="tabular"/>
                            <w14:cntxtAlts w14:val="1"/>
                            <w14:stylisticSets><w14:styleSet w14:id="1" w14:val="1"/></w14:stylisticSets>
                            <rocx:fontVars>
                                <rocx:axis rocx:tag="wght" rocx:val="650"/>
                                <rocx:axis rocx:tag="wdth" rocx:val="95"/>
                            </rocx:fontVars>
                        </w:rPr>
                        <w:t>ropped capitals with ffi fl ligatures 0123456789 and multi-line composer balance in bundled-only mode.</w:t>
                    </w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:framePr w:dropCap="margin" w:lines="2" w:hSpace="80" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:ascii="Caladea" w:hAnsi="Caladea"/><w:sz w:val="24"/></w:rPr><w:t>M</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:rPr><w:rFonts w:ascii="Caladea" w:hAnsi="Caladea"/><w:sz w:val="22"/></w:rPr><w:t>argin drop cap paragraph continues cleanly across lines.</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/><w:framePr w:dropCap="drop" w:lines="2" w:hSpace="100" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:cs="Liberation Sans"/><w:sz w:val="24"/></w:rPr><w:t>ש</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>
                    <w:r><w:rPr><w:rFonts w:cs="Liberation Sans"/><w:sz w:val="22"/></w:rPr><w:t>לום עולם עם אות פתיח גדולה מימין לשמאל.</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="rocxParagraphComposer" w:uri="{ROCX_EXT_NS}" w:val="multiLine"/></w:compat></w:settings>"#
    );
    let zip = write_zip_deterministic(&[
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
    .expect("m16 zip");

    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open m16 zip")
        .0;
    let run_once = || {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let measurer =
            ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let pages =
            paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
        (layout, pages)
    };
    let (layout_a, pages_a) = run_once();
    let (layout_b, pages_b) = run_once();
    assert_eq!(layout_a.layout_hash(), layout_b.layout_hash());
    assert_eq!(pages_a.len(), pages_b.len());
    assert!(!pages_a.is_empty());
    for (pa, pb) in pages_a.iter().zip(pages_b.iter()) {
        assert_eq!(pa.content_hash(), pb.content_hash());
    }
}
