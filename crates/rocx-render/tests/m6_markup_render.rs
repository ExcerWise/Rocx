#![forbid(unsafe_code)]

//! Task 7 Layer-3 strictly downward bundled-only `vello_cpu` markup render determinism suite.

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{DocumentLayout, LayoutOptions, layout_document_full};
use rocx_paint_ir::{PaintOptions, Rgba8, paint_document_layout_with_semantics};
use rocx_render::{FontRegistryGlyphProvider, RgbaTile, TileRequest, rasterize_page_tile};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, OoxmlProperty, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, TransactionOptions, TreeDocOp,
    TreePackageStore, WML_NS, validate_package_invariants, write_zip_deterministic,
};

fn build_tracked_commented_pkg() -> OoxmlPackage {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">Baseline paragraph text for markup rendering. </w:t></w:r></w:p><w:p><w:r><w:t>Formatted baseline line.</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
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
    .expect("build base zip");

    let base_pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open base pkg")
        .0;
    let mut store = TreePackageStore::new(base_pkg);
    let p0 = store.body().index().paragraphs()[0];
    let p1 = store.body().index().paragraphs()[1];

    store
        .transact_story(
            StoryScope::Body,
            [
                TreeDocOp::SetTrackRevisions { enabled: true },
                TreeDocOp::InsertTrackedText {
                    paragraph_id: p0,
                    offset: 9,
                    text: "inserted ".to_owned(),
                    revision_id: 1,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T12:00:00Z".to_owned(),
                },
                TreeDocOp::DeleteTrackedRange {
                    paragraph_id: p0,
                    start: 33,
                    end: 42,
                    revision_id: 2,
                    author: "Bob".to_owned(),
                    date: "2026-11-22T12:01:00Z".to_owned(),
                },
                TreeDocOp::SetRunPropertiesTracked {
                    paragraph_id: p1,
                    start: 0,
                    end: 9,
                    properties: vec![OoxmlProperty::flag("b")],
                    revision_id: 3,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T12:02:00Z".to_owned(),
                },
                TreeDocOp::CreateComment {
                    comment_id: "1".to_owned(),
                    para_id: "00000010".to_owned(),
                    author: "Alice".to_owned(),
                    initials: "AL".to_owned(),
                    date: "2026-11-22T12:03:00Z".to_owned(),
                    text: "Review markup highlight".to_owned(),
                    anchor_paragraph_id: p0,
                    start: 0,
                    end: 18,
                },
                TreeDocOp::ReplyToComment {
                    comment_id: "2".to_owned(),
                    para_id: "00000011".to_owned(),
                    parent_para_id: "00000010".to_owned(),
                    author: "Bob".to_owned(),
                    initials: "BB".to_owned(),
                    date: "2026-11-22T12:04:00Z".to_owned(),
                    text: "Confirmed".to_owned(),
                },
            ],
            TransactionOptions::default(),
        )
        .expect("author tracked + commented package");

    validate_package_invariants(store.package()).expect("valid tracked package");
    let saved = store.package().to_bytes().expect("save tracked package");
    OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT)
        .expect("reopen tracked package")
        .0
}

fn render_mode_twice(
    pkg: &OoxmlPackage,
    fonts: &Arc<FontRegistry>,
    measurer: &ShapedTextMeasurer,
    mode: MarkupViewMode,
    show_comment_highlights: bool,
) -> (DocumentLayout, RgbaTile, RgbaTile) {
    let layout = layout_document_full(
        pkg,
        measurer,
        None,
        &LayoutOptions {
            markup_mode: mode,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("layout mode");

    let (pages, _sems) = paint_document_layout_with_semantics(
        &layout,
        pkg,
        fonts,
        &PaintOptions {
            markup_mode: mode,
            show_comment_highlights,
            active_comment_id: show_comment_highlights.then(|| "1".to_owned()),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint mode");

    let page = &pages[0];
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: page.width_pt.round() as u32,
        height_px: page.height_pt.round() as u32,
    };
    let provider = FontRegistryGlyphProvider(fonts);
    let tile_a = rasterize_page_tile(page, &req, &provider).expect("rasterize first pass");
    let tile_b = rasterize_page_tile(page, &req, &provider).expect("rasterize second pass");
    (layout, tile_a, tile_b)
}

fn count_non_white_in_rect(tile: &RgbaTile, x0: usize, y0: usize, x1: usize, y1: usize) -> usize {
    let w = tile.width_px as usize;
    let h = tile.height_px as usize;
    let max_x = x1.min(w);
    let max_y = y1.min(h);
    let mut count = 0usize;
    for y in y0.min(max_y)..max_y {
        for x in x0.min(max_x)..max_x {
            let idx = (y * w + x) * 4;
            if tile.pixels[idx..idx + 4] != [255, 255, 255, 255] {
                count += 1;
            }
        }
    }
    count
}

fn rect_pixels_differ(
    a: &RgbaTile,
    b: &RgbaTile,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> bool {
    let w = a.width_px as usize;
    let max_x = x1.min(w);
    let max_y = y1.min(a.height_px as usize);
    for y in y0.min(max_y)..max_y {
        for x in x0.min(max_x)..max_x {
            let idx = (y * w + x) * 4;
            if a.pixels[idx..idx + 4] != b.pixels[idx..idx + 4] {
                return true;
            }
        }
    }
    false
}

#[test]
fn bundled_only_markup_render_is_deterministic_across_modes() {
    let pkg = build_tracked_commented_pkg();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let (all_layout, all_a, all_b) =
        render_mode_twice(&pkg, &fonts, &measurer, MarkupViewMode::AllMarkup, true);
    let (all_no_hl_layout, all_no_hl_a, all_no_hl_b) =
        render_mode_twice(&pkg, &fonts, &measurer, MarkupViewMode::AllMarkup, false);
    let (simple_layout, simple_a, simple_b) =
        render_mode_twice(&pkg, &fonts, &measurer, MarkupViewMode::SimpleMarkup, false);
    let (no_layout, no_a, no_b) =
        render_mode_twice(&pkg, &fonts, &measurer, MarkupViewMode::NoMarkup, false);
    let (orig_layout, orig_a, orig_b) =
        render_mode_twice(&pkg, &fonts, &measurer, MarkupViewMode::Original, false);

    // Every mode must produce byte-identical repeated rasterizations and visible ink.
    for (label, tile_1, tile_2) in [
        ("AllMarkup", &all_a, &all_b),
        ("AllMarkupNoHighlight", &all_no_hl_a, &all_no_hl_b),
        ("SimpleMarkup", &simple_a, &simple_b),
        ("NoMarkup", &no_a, &no_b),
        ("Original", &orig_a, &orig_b),
    ] {
        assert_eq!(tile_1.pixel_hash(), tile_2.pixel_hash(), "{label} hash");
        assert_eq!(tile_1.pixels, tile_2.pixels, "{label} bytes");
        let ink = count_non_white_in_rect(
            tile_1,
            0,
            0,
            tile_1.width_px as usize,
            tile_1.height_px as usize,
        );
        assert!(ink > 100, "{label} must paint visible pixels, got {ink}");
    }

    // All 4 markup view modes must yield distinct rendered pixel hashes.
    let mode_hashes = BTreeSet::from([
        all_a.pixel_hash(),
        simple_a.pixel_hash(),
        no_a.pixel_hash(),
        orig_a.pixel_hash(),
    ]);
    assert_eq!(mode_hashes.len(), 4);
    assert_ne!(all_a.pixel_hash(), no_a.pixel_hash());
    assert_ne!(all_a.pixels, no_a.pixels);

    // Verify outer left margin change-bar pixels appear in AllMarkup/SimpleMarkup and never in NoMarkup/Original.
    let margin_x_end = (all_layout.pages[0].content_rect.x0.floor() as usize).saturating_sub(2);
    assert!(count_non_white_in_rect(&all_a, 0, 0, margin_x_end, all_a.height_px as usize) > 0);
    assert!(
        count_non_white_in_rect(&simple_a, 0, 0, margin_x_end, simple_a.height_px as usize) > 0
    );
    assert_eq!(
        count_non_white_in_rect(&no_a, 0, 0, margin_x_end, no_a.height_px as usize),
        0
    );
    assert_eq!(
        count_non_white_in_rect(&orig_a, 0, 0, margin_x_end, orig_a.height_px as usize),
        0
    );
    assert_eq!(all_no_hl_layout.pages.len(), 1);
    assert_eq!(simple_layout.pages.len(), 1);
    assert_eq!(no_layout.pages.len(), 1);
    assert_eq!(orig_layout.pages.len(), 1);

    // Verify comment highlight region alters actual rasterized pixels in AllMarkup.
    let hl = all_layout.pages[0]
        .comment_highlights
        .first()
        .expect("comment highlight region");
    assert!(hl.width_pt > 0.0 && hl.height_pt > 0.0);
    let hx0 = hl.x_pt.floor().max(0.0) as usize;
    let hy0 = hl.y_pt.floor().max(0.0) as usize;
    let hx1 = (hl.x_pt + hl.width_pt).ceil().max(0.0) as usize;
    let hy1 = (hl.y_pt + hl.height_pt).ceil().max(0.0) as usize;
    assert!(rect_pixels_differ(&all_a, &all_no_hl_a, hx0, hy0, hx1, hy1));
    assert_ne!(all_a.pixel_hash(), all_no_hl_a.pixel_hash());
}
