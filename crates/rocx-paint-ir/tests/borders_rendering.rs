//! Task 4 TDD tests for `rocx-paint-ir` border rendering:
//! - `w:pgBorders/@w:zOrder` (`back` before body vs `front` after body)
//! - `w:shadow="1"` restricting drop shadow to `bottom` & `right` edges only
//! - Compound borders (`triple`, `thinThick*`, `thickThin*`, `inset`/`outset`, `wave`)

#![forbid(unsafe_code)]

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, Rgba8};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

fn build_pkg(doc_xml: &str) -> OoxmlPackage {
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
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
    let entries = vec![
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
    let bytes = write_zip_deterministic(&entries).expect("zip");
    OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
        .expect("open")
        .0
}

fn paint_doc(doc_xml: &str) -> Vec<DisplayCommand> {
    let pkg = build_pkg(doc_xml);
    let registry = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&registry));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let painted =
        paint_document_layout(&layout, &pkg, &registry, &PaintOptions::default()).expect("paint");
    painted[0].commands.clone()
}

fn is_stroke_with_color(cmd: &DisplayCommand, target: Rgba8) -> bool {
    match cmd {
        DisplayCommand::StrokePath { color, .. }
        | DisplayCommand::StrokePathStyled { color, .. } => *color == target,
        _ => false,
    }
}

#[test]
fn page_border_zorder_back_vs_front_orders_relative_to_body_text() {
    let mk = |z_order: &str| {
        format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                  <w:pgSz w:w="12240" w:h="15840"/>
                  <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                  <w:pgBorders w:offsetFrom="page" w:zOrder="{z_order}">
                    <w:top w:val="single" w:sz="12" w:space="24" w:color="FF0000"/>
                  </w:pgBorders>
                </w:sectPr>
              </w:body>
            </w:document>"#
        )
    };
    let red = Rgba8::rgb(0xFF, 0x00, 0x00);

    let back_cmds = paint_doc(&mk("back"));
    let back_border_idx = back_cmds
        .iter()
        .position(|c| is_stroke_with_color(c, red))
        .expect("back page border stroke");
    let back_glyph_idx = back_cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
        .expect("body glyph");
    assert!(
        back_border_idx < back_glyph_idx,
        "zOrder=\"back\" must paint before body glyphs ({back_border_idx} < {back_glyph_idx})"
    );

    let front_cmds = paint_doc(&mk("front"));
    let front_border_idx = front_cmds
        .iter()
        .position(|c| is_stroke_with_color(c, red))
        .expect("front page border stroke");
    let front_glyph_idx = front_cmds
        .iter()
        .position(|c| matches!(c, DisplayCommand::DrawGlyphRun { .. }))
        .expect("body glyph");
    assert!(
        front_border_idx > front_glyph_idx,
        "zOrder=\"front\" must paint after body glyphs ({front_border_idx} > {front_glyph_idx})"
    );
}

#[test]
fn paragraph_shadow_border_draws_shadow_only_on_bottom_and_right() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p>
              <w:pPr>
                <w:pBdr>
                  <w:top w:val="single" w:sz="12" w:space="4" w:color="112233" w:shadow="1"/>
                  <w:left w:val="single" w:sz="12" w:space="4" w:color="112233" w:shadow="1"/>
                  <w:bottom w:val="single" w:sz="12" w:space="4" w:color="112233" w:shadow="1"/>
                  <w:right w:val="single" w:sz="12" w:space="4" w:color="112233" w:shadow="1"/>
                </w:pBdr>
              </w:pPr>
              <w:r><w:t>Shadow box</w:t></w:r>
            </w:p>
          </w:body>
        </w:document>"#
    );
    let cmds = paint_doc(&doc);
    let border_rgb = Rgba8::rgb(0x11, 0x22, 0x33);
    let main_strokes: usize = cmds
        .iter()
        .filter(|c| is_stroke_with_color(c, border_rgb))
        .count();
    let shadow_strokes: usize = cmds
        .iter()
        .filter(|c| match c {
            DisplayCommand::StrokePath { color, .. }
            | DisplayCommand::StrokePathStyled { color, .. } => {
                *color != border_rgb
                    && color.a > 0
                    && color.r <= 32
                    && color.g <= 32
                    && color.b <= 32
            }
            _ => false,
        })
        .count();
    assert_eq!(main_strokes, 4, "expected 4 main border edges");
    assert_eq!(
        shadow_strokes, 2,
        "expected drop shadow strokes ONLY on bottom and right edges, got {shadow_strokes}"
    );
}

#[test]
fn compound_border_styles_emit_multi_stroke_and_wave_geometry() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p>
              <w:pPr><w:pBdr><w:bottom w:val="triple" w:sz="12" w:space="4" w:color="AA0000"/></w:pBdr></w:pPr>
              <w:r><w:t>Triple</w:t></w:r>
            </w:p>
            <w:p>
              <w:pPr><w:pBdr><w:bottom w:val="thinThickLargeGap" w:sz="24" w:space="4" w:color="00AA00"/></w:pBdr></w:pPr>
              <w:r><w:t>ThinThick</w:t></w:r>
            </w:p>
            <w:p>
              <w:pPr><w:pBdr><w:bottom w:val="wave" w:sz="12" w:space="4" w:color="0000AA"/></w:pBdr></w:pPr>
              <w:r><w:t>Wave</w:t></w:r>
            </w:p>
          </w:body>
        </w:document>"#
    );
    let cmds = paint_doc(&doc);
    let triple_count = cmds
        .iter()
        .filter(|c| is_stroke_with_color(c, Rgba8::rgb(0xAA, 0x00, 0x00)))
        .count();
    assert_eq!(
        triple_count, 3,
        "triple border must emit 3 parallel strokes"
    );

    let thin_thick_widths: Vec<f64> = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokePath {
                color, width_pt, ..
            } if *color == Rgba8::rgb(0x00, 0xAA, 0x00) => Some(*width_pt),
            _ => None,
        })
        .collect();
    assert_eq!(
        thin_thick_widths.len(),
        2,
        "thinThickLargeGap must emit 2 distinct strokes"
    );
    assert!(
        (thin_thick_widths[0] - thin_thick_widths[1]).abs() > 0.25,
        "thinThickLargeGap strokes must have distinct widths: {thin_thick_widths:?}"
    );

    let wave_els = cmds
        .iter()
        .filter_map(|c| match c {
            DisplayCommand::StrokePath { path, color, .. }
                if *color == Rgba8::rgb(0x00, 0x00, 0xAA) =>
            {
                Some(path.elements().len())
            }
            _ => None,
        })
        .sum::<usize>();
    assert!(
        wave_els > 8,
        "wave border must emit multi-segment undulating wave path, got {wave_els} path elements"
    );
}

#[test]
fn decorative_art_page_borders_render_bounded_vector_motifs_and_unknown_warns() {
    use rocx_contracts::FidelityDiagnosticKind;
    use rocx_paint_ir::painter::paint_document_layout_with_diagnostics;

    let art_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p><w:r><w:t>Art Page Border Body</w:t></w:r></w:p>
            <w:sectPr>
              <w:pgSz w:w="12240" w:h="15840"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
              <w:pgBorders w:offsetFrom="page">
                <w:top w:val="apples" w:sz="24" w:space="4" w:color="CC2200"/>
                <w:bottom w:val="stars" w:sz="20" w:space="4" w:color="E5A000"/>
                <w:left w:val="hearts" w:sz="16" w:space="4" w:color="DD3366"/>
                <w:right w:val="trees" w:sz="18" w:space="4" w:color="228833"/>
              </w:pgBorders>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let registry = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&registry));
    let pkg = build_pkg(&art_doc);
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let (pages, _sem, diag) =
        paint_document_layout_with_diagnostics(&layout, &pkg, &registry, &PaintOptions::default())
            .expect("paint");

    let unsupported_count = diag
        .entries()
        .iter()
        .filter(|e| e.kind == FidelityDiagnosticKind::UnsupportedBorderStyle)
        .count();
    assert_eq!(
        unsupported_count, 0,
        "recognized art borders must not emit UnsupportedBorderStyle"
    );

    let fill_count = pages[0]
        .commands
        .iter()
        .filter(|c| matches!(c, DisplayCommand::FillPath { .. }))
        .count();
    assert!(
        (16..2000).contains(&fill_count),
        "expected bounded procedural art border FillPath tiles (fills={fill_count})"
    );

    // Additional recognized families (confetti, diamondsgray, snowflakes) render cleanly.
    let more_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p><w:r><w:t>More Art</w:t></w:r></w:p>
            <w:sectPr>
              <w:pgSz w:w="12240" w:h="15840"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
              <w:pgBorders w:offsetFrom="page">
                <w:top w:val="flowers" w:sz="18" w:space="4" w:color="3366CC"/>
                <w:bottom w:val="checkedBarBlack" w:sz="16" w:space="4" w:color="222222"/>
                <w:left w:val="sawtooth" w:sz="16" w:space="4" w:color="666666"/>
                <w:right w:val="lightning" w:sz="16" w:space="4" w:color="0099CC"/>
              </w:pgBorders>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let pkg_more = build_pkg(&more_doc);
    let layout_more = layout_document_full(&pkg_more, &measurer, None, &LayoutOptions::default())
        .expect("layout");
    let (p2, _s2, diag_more) = paint_document_layout_with_diagnostics(
        &layout_more,
        &pkg_more,
        &registry,
        &PaintOptions::default(),
    )
    .expect("paint more");
    assert!(
        p2[0]
            .commands
            .iter()
            .any(|c| matches!(c, DisplayCommand::StrokePath { .. })),
        "expected StrokePath primitives for snowflake/confetti motifs"
    );
    assert!(
        !diag_more
            .entries()
            .iter()
            .any(|e| e.kind == FidelityDiagnosticKind::UnsupportedBorderStyle)
    );

    // Truly unknown rare clip-art ID emits UnsupportedBorderStyle fallback diagnostic.
    let unknown_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
          <w:body>
            <w:p><w:r><w:t>Unknown</w:t></w:r></w:p>
            <w:sectPr>
              <w:pgSz w:w="12240" w:h="15840"/>
              <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
              <w:pgBorders w:offsetFrom="page">
                <w:top w:val="unknownClipArt99" w:sz="16" w:space="4" w:color="000000"/>
              </w:pgBorders>
            </w:sectPr>
          </w:body>
        </w:document>"#
    );
    let pkg_unk = build_pkg(&unknown_doc);
    let layout_unk =
        layout_document_full(&pkg_unk, &measurer, None, &LayoutOptions::default()).expect("layout");
    let (_p3, _s3, diag_unk) = paint_document_layout_with_diagnostics(
        &layout_unk,
        &pkg_unk,
        &registry,
        &PaintOptions::default(),
    )
    .expect("paint unk");
    assert!(diag_unk.entries().iter().any(|e| {
        e.kind == FidelityDiagnosticKind::UnsupportedBorderStyle
            && e.code == "border_fallback_solid"
    }));
}
